mod catalog;
mod inventory;
mod media;

use async_trait::async_trait;
use chrono::Utc;
use eventrent_core::{
    normalize_for_search, run_in_tx, AuditLogEntry, AuditStore, BrandingStore, CatalogStore,
    CoreError, Customer, CustomerAddress, CustomerContact, CustomerCursor, CustomerFilter,
    CustomerPage, CustomerStore, CustomerWithDetails, DocumentType, InventoryStore, Result, Role,
    RoleStore, RoleWithPermissions, StoreBundle, Tenant, TenantBranding, TenantSetting,
    TenantSettingStore, TenantStore, TransactionManager, TransactionPolicy, TxStoreBundle,
    UpdateBrandingInput, UserRecord, UserStore, UserWithRole, Venue, VenueContact, VenueCursor,
    VenueFilter, VenueListItem, VenuePage, VenueSpace, VenueStore, VenueWithDetails,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Pool, Row, Sqlite};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

pub use sqlx;
pub type DbPool = Pool<Sqlite>;
pub const CURRENT_MAX_MIGRATION: i64 = 11;

pub(crate) fn map_sqlx_err(err: sqlx::Error) -> CoreError {
    match &err {
        sqlx::Error::Database(db_err) => {
            if let Some(code) = db_err.code() {
                match code.as_ref() {
                    // SQLite BUSY (5) e códigos estendidos: 261, 517, 773
                    // SQLite LOCKED (6) e códigos estendidos: 262, 518
                    "5" | "6" | "261" | "517" | "773" | "262" | "518" => {
                        return CoreError::TransientConflict(format!(
                            "SQLite ocupado ou bloqueado (código {code}): {}",
                            db_err.message()
                        ));
                    }
                    // SQLite UNIQUE (2067) e PRIMARY KEY (1555)
                    "2067" | "1555" => {
                        return CoreError::Conflict("Registro conflitante já existe.".to_string());
                    }
                    // SQLite FOREIGN KEY (787)
                    "787" => {
                        return CoreError::Validation(
                            "Registro relacionado não encontrado ou inválido.".to_string(),
                        );
                    }
                    // SQLite CHECK constraint (275)
                    "275" => {
                        return CoreError::Validation(
                            "Operação viola restrição de integridade ou saldo mínimo de estoque."
                                .to_string(),
                        );
                    }
                    // SQLite TRIGGER ABORT (1811)
                    "1811" => {
                        return CoreError::Validation(format!(
                            "Operação bloqueada por regra de integridade do banco: {}",
                            db_err.message()
                        ));
                    }
                    _ => {}
                }
            }
            // NUNCA expor texto cru do SQL para o usuário/frontend.
            // Registrar em log estruturado com tracing::error! e retornar mensagem genérica segura.
            tracing::error!(
                code = db_err.code().as_deref().unwrap_or("none"),
                message = %db_err.message(),
                "Erro interno de banco de dados SQLite não mapeado"
            );
            CoreError::Database("Erro interno de banco de dados. Operação cancelada.".to_string())
        }
        sqlx::Error::PoolTimedOut => {
            CoreError::TransientConflict("Timeout ao adquirir conexão do pool".to_string())
        }
        _ => {
            tracing::error!(error = %err, "Erro interno sqlx não mapeado");
            CoreError::Database("Erro interno de banco de dados. Operação cancelada.".to_string())
        }
    }
}

/// Inicializa o banco de dados SQLite em arquivo usando `SqliteConnectOptions::new().filename(path)`,
/// garantindo compatibilidade com caminhos contendo espaços e acentuação no Windows, macOS e Linux.
pub async fn init_db(db_path: &Path) -> Result<DbPool> {
    let connection_options = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(std::time::Duration::from_secs(5));

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(connection_options)
        .await
        .map_err(map_sqlx_err)?;

    run_migrations(&pool).await?;

    Ok(pool)
}

/// Inicializa um banco SQLite em memória isolado para testes automatizados.
pub async fn init_memory_db() -> Result<DbPool> {
    let connection_options = SqliteConnectOptions::from_str("sqlite::memory:")
        .map_err(map_sqlx_err)?
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_secs(5));

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(connection_options)
        .await
        .map_err(map_sqlx_err)?;

    run_migrations(&pool).await?;

    Ok(pool)
}

pub async fn run_migrations(pool: &DbPool) -> Result<()> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        .map_err(|e| CoreError::Migration(e.to_string()))?;
    Ok(())
}

#[derive(Clone)]
pub enum SqliteExecutor {
    Pool(DbPool),
    Tx(Arc<tokio::sync::Mutex<Option<sqlx::Transaction<'static, Sqlite>>>>),
}

impl SqliteExecutor {
    pub async fn fetch_optional<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<Option<sqlx::sqlite::SqliteRow>> {
        match self {
            Self::Pool(pool) => query.fetch_optional(pool).await.map_err(map_sqlx_err),
            Self::Tx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    CoreError::Database("Transação SQLite já foi finalizada ou abortada".into())
                })?;
                query.fetch_optional(&mut **tx).await.map_err(map_sqlx_err)
            }
        }
    }

    pub async fn fetch_one<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<sqlx::sqlite::SqliteRow> {
        match self {
            Self::Pool(pool) => query.fetch_one(pool).await.map_err(map_sqlx_err),
            Self::Tx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    CoreError::Database("Transação SQLite já foi finalizada ou abortada".into())
                })?;
                query.fetch_one(&mut **tx).await.map_err(map_sqlx_err)
            }
        }
    }

    pub async fn fetch_all<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<Vec<sqlx::sqlite::SqliteRow>> {
        match self {
            Self::Pool(pool) => query.fetch_all(pool).await.map_err(map_sqlx_err),
            Self::Tx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    CoreError::Database("Transação SQLite já foi finalizada ou abortada".into())
                })?;
                query.fetch_all(&mut **tx).await.map_err(map_sqlx_err)
            }
        }
    }

    pub async fn execute<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<sqlx::sqlite::SqliteQueryResult> {
        match self {
            Self::Pool(pool) => query.execute(pool).await.map_err(map_sqlx_err),
            Self::Tx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    CoreError::Database("Transação SQLite já foi finalizada ou abortada".into())
                })?;
                query.execute(&mut **tx).await.map_err(map_sqlx_err)
            }
        }
    }
}

#[derive(Clone)]
pub struct SqliteTxManager {
    pub pool: DbPool,
}

#[async_trait]
impl TransactionManager for SqliteTxManager {
    async fn begin_transaction(&self) -> Result<Box<dyn TxStoreBundle>> {
        let tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(map_sqlx_err)?;
        let tx_mutex = Arc::new(tokio::sync::Mutex::new(Some(tx)));
        let store = SqliteStore {
            executor: SqliteExecutor::Tx(tx_mutex.clone()),
        };
        let arc = Arc::new(store);
        Ok(Box::new(SqliteTxStoreBundle {
            tx: tx_mutex,
            tenants: arc.clone(),
            branding: arc.clone(),
            roles: arc.clone(),
            users: arc.clone(),
            audit: arc.clone(),
            customers: arc.clone(),
            venues: arc.clone(),
            settings: arc.clone(),
            catalog: arc.clone(),
            inventory: arc,
        }))
    }
}

pub struct SqliteTxStoreBundle {
    pub(crate) tx: Arc<tokio::sync::Mutex<Option<sqlx::Transaction<'static, Sqlite>>>>,
    pub tenants: Arc<dyn TenantStore>,
    pub branding: Arc<dyn BrandingStore>,
    pub roles: Arc<dyn RoleStore>,
    pub users: Arc<dyn UserStore>,
    pub audit: Arc<dyn AuditStore>,
    pub customers: Arc<dyn CustomerStore>,
    pub venues: Arc<dyn VenueStore>,
    pub settings: Arc<dyn TenantSettingStore>,
    pub catalog: Arc<dyn CatalogStore>,
    pub inventory: Arc<dyn InventoryStore>,
}

#[async_trait]
impl TxStoreBundle for SqliteTxStoreBundle {
    fn tenants(&self) -> &dyn TenantStore {
        self.tenants.as_ref()
    }

    fn branding(&self) -> &dyn BrandingStore {
        self.branding.as_ref()
    }

    fn roles(&self) -> &dyn RoleStore {
        self.roles.as_ref()
    }

    fn users(&self) -> &dyn UserStore {
        self.users.as_ref()
    }

    fn audit(&self) -> &dyn AuditStore {
        self.audit.as_ref()
    }

    fn customers(&self) -> &dyn CustomerStore {
        self.customers.as_ref()
    }

    fn venues(&self) -> &dyn VenueStore {
        self.venues.as_ref()
    }

    fn settings(&self) -> &dyn TenantSettingStore {
        self.settings.as_ref()
    }

    fn catalog(&self) -> &dyn CatalogStore {
        self.catalog.as_ref()
    }

    fn inventory(&self) -> &dyn InventoryStore {
        self.inventory.as_ref()
    }

    async fn commit(self: Box<Self>) -> Result<()> {
        let mut guard = self.tx.lock().await;
        if let Some(tx) = guard.take() {
            tx.commit().await.map_err(map_sqlx_err)?;
        }
        Ok(())
    }

    async fn rollback(self: Box<Self>) -> Result<()> {
        let mut guard = self.tx.lock().await;
        if let Some(tx) = guard.take() {
            tx.rollback().await.map_err(map_sqlx_err)?;
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct SqliteStore {
    executor: SqliteExecutor,
}

impl SqliteStore {
    pub fn new(pool: DbPool) -> Self {
        Self {
            executor: SqliteExecutor::Pool(pool),
        }
    }

    pub fn from_executor(executor: SqliteExecutor) -> Self {
        Self { executor }
    }

    pub fn pool(&self) -> Option<&DbPool> {
        match &self.executor {
            SqliteExecutor::Pool(p) => Some(p),
            SqliteExecutor::Tx(_) => None,
        }
    }

    pub fn executor(&self) -> &SqliteExecutor {
        &self.executor
    }

    pub fn into_bundle(self) -> StoreBundle {
        let tx_manager: Option<Arc<dyn TransactionManager>> = match &self.executor {
            SqliteExecutor::Pool(pool) => Some(Arc::new(SqliteTxManager { pool: pool.clone() })),
            SqliteExecutor::Tx(_) => None,
        };
        let arc = Arc::new(self);
        StoreBundle {
            tenants: arc.clone(),
            branding: arc.clone(),
            roles: arc.clone(),
            users: arc.clone(),
            audit: arc.clone(),
            customers: arc.clone(),
            venues: arc.clone(),
            settings: arc.clone(),
            catalog: arc.clone(),
            inventory: arc,
            tx_manager,
        }
    }

    pub async fn fetch_optional<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<Option<sqlx::sqlite::SqliteRow>> {
        self.executor.fetch_optional(query).await
    }

    pub async fn fetch_one<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<sqlx::sqlite::SqliteRow> {
        self.executor.fetch_one(query).await
    }

    pub async fn fetch_all<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<Vec<sqlx::sqlite::SqliteRow>> {
        self.executor.fetch_all(query).await
    }

    pub async fn execute<'a>(
        &self,
        query: sqlx::query::Query<'a, Sqlite, sqlx::sqlite::SqliteArguments<'a>>,
    ) -> Result<sqlx::sqlite::SqliteQueryResult> {
        self.executor.execute(query).await
    }

    async fn load_permissions_for_role(&self, role_id: &str) -> Result<Vec<String>> {
        let rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT permission
                    FROM role_permission
                    WHERE role_id = ? AND deleted_at IS NULL
                    ORDER BY permission ASC
                    "#,
                )
                .bind(role_id),
            )
            .await?;

        Ok(rows.into_iter().map(|r| r.get("permission")).collect())
    }
}

#[async_trait]
impl TenantStore for SqliteStore {
    async fn find_by_id(&self, id: &str) -> Result<Option<Tenant>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, slug, document_number,
                           created_at, updated_at, deleted_at, created_by
                    FROM tenant
                    WHERE id = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(id),
            )
            .await?;

        Ok(row.map(|r| Tenant {
            id: r.get("id"),
            tenant_id: r.get("tenant_id"),
            name: r.get("name"),
            slug: r.get("slug"),
            document_number: r.get("document_number"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            deleted_at: r.get("deleted_at"),
            created_by: r.get("created_by"),
        }))
    }

    async fn find_by_slug(&self, slug: &str) -> Result<Option<Tenant>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, slug, document_number,
                           created_at, updated_at, deleted_at, created_by
                    FROM tenant
                    WHERE slug = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(slug),
            )
            .await?;

        Ok(row.map(|r| Tenant {
            id: r.get("id"),
            tenant_id: r.get("tenant_id"),
            name: r.get("name"),
            slug: r.get("slug"),
            document_number: r.get("document_number"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            deleted_at: r.get("deleted_at"),
            created_by: r.get("created_by"),
        }))
    }

    async fn create(&self, tenant: &Tenant) -> Result<Tenant> {
        self.execute(
            sqlx::query(
                r#"
                INSERT INTO tenant (
                    id, tenant_id, name, slug, document_number,
                    created_at, updated_at, deleted_at, created_by
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(&tenant.id)
            .bind(&tenant.tenant_id)
            .bind(&tenant.name)
            .bind(&tenant.slug)
            .bind(&tenant.document_number)
            .bind(&tenant.created_at)
            .bind(&tenant.updated_at)
            .bind(&tenant.deleted_at)
            .bind(&tenant.created_by),
        )
        .await?;

        Ok(tenant.clone())
    }

    async fn update_name(&self, id: &str, name: &str, updated_at: &str) -> Result<Tenant> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE tenant
                SET name = ?, updated_at = ?
                WHERE id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(name)
            .bind(updated_at)
            .bind(id),
        )
        .await?;

        TenantStore::find_by_id(self, id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("Tenant {id}")))
    }
}

#[async_trait]
impl BrandingStore for SqliteStore {
    async fn get_by_tenant_id(&self, tenant_id: &str) -> Result<Option<TenantBranding>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, company_name, primary_color, secondary_color,
                           accent_color, logo_url, logo_dark_url, icon_url, favicon_url,
                           created_at, updated_at, deleted_at, created_by
                    FROM tenant_branding
                    WHERE tenant_id = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id),
            )
            .await?;

        Ok(row.map(|r| TenantBranding {
            id: r.get("id"),
            tenant_id: r.get("tenant_id"),
            company_name: r.get("company_name"),
            primary_color: r.get("primary_color"),
            secondary_color: r.get("secondary_color"),
            accent_color: r.get("accent_color"),
            logo_url: r.get("logo_url"),
            logo_dark_url: r.get("logo_dark_url"),
            icon_url: r.get("icon_url"),
            favicon_url: r.get("favicon_url"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            deleted_at: r.get("deleted_at"),
            created_by: r.get("created_by"),
        }))
    }

    async fn save(&self, tenant_id: &str, input: &UpdateBrandingInput) -> Result<TenantBranding> {
        let existing = self.get_by_tenant_id(tenant_id).await?;
        let now = Utc::now().to_rfc3339();

        if let Some(mut branding) = existing {
            self.execute(
                sqlx::query(
                    r#"
                    UPDATE tenant_branding
                    SET company_name = ?, primary_color = ?, secondary_color = ?,
                        accent_color = ?, logo_url = ?, logo_dark_url = ?, icon_url = ?, updated_at = ?
                    WHERE id = ? AND deleted_at IS NULL
                    "#,
                )
                .bind(&input.company_name)
                .bind(&input.primary_color)
                .bind(&input.secondary_color)
                .bind(&input.accent_color)
                .bind(&input.logo_url)
                .bind(&input.logo_dark_url)
                .bind(&input.icon_url)
                .bind(&now)
                .bind(&branding.id),
            )
            .await?;

            branding.company_name = input.company_name.clone();
            branding.primary_color = input.primary_color.clone();
            branding.secondary_color = input.secondary_color.clone();
            branding.accent_color = input.accent_color.clone();
            branding.logo_url = input.logo_url.clone();
            branding.logo_dark_url = input.logo_dark_url.clone();
            branding.icon_url = input.icon_url.clone();
            branding.updated_at = now;

            Ok(branding)
        } else {
            let new_id = Uuid::now_v7().to_string();

            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO tenant_branding (
                        id, tenant_id, company_name, primary_color, secondary_color,
                        accent_color, logo_url, logo_dark_url, icon_url, favicon_url,
                        created_at, updated_at, deleted_at, created_by
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, NULL, NULL)
                    "#,
                )
                .bind(&new_id)
                .bind(tenant_id)
                .bind(&input.company_name)
                .bind(&input.primary_color)
                .bind(&input.secondary_color)
                .bind(&input.accent_color)
                .bind(&input.logo_url)
                .bind(&input.logo_dark_url)
                .bind(&input.icon_url)
                .bind(&now)
                .bind(&now),
            )
            .await?;

            self.get_by_tenant_id(tenant_id)
                .await?
                .ok_or_else(|| CoreError::NotFound(format!("Tenant branding for {tenant_id}")))
        }
    }
}

#[async_trait]
impl RoleStore for SqliteStore {
    async fn list_by_tenant(&self, tenant_id: &str) -> Result<Vec<RoleWithPermissions>> {
        let rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, slug, description, is_system,
                           created_at, updated_at, deleted_at, created_by
                    FROM role
                    WHERE tenant_id = ? AND deleted_at IS NULL
                    ORDER BY is_system DESC, name ASC
                    "#,
                )
                .bind(tenant_id),
            )
            .await?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let role_id: String = r.get("id");
            let permissions = self.load_permissions_for_role(&role_id).await?;
            let is_system_int: i64 = r.get("is_system");
            out.push(RoleWithPermissions {
                id: role_id,
                tenant_id: r.get("tenant_id"),
                name: r.get("name"),
                slug: r.get("slug"),
                description: r.get("description"),
                is_system: is_system_int != 0,
                permissions,
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
                deleted_at: r.get("deleted_at"),
                created_by: r.get("created_by"),
            });
        }

        Ok(out)
    }

    async fn find_by_id(
        &self,
        tenant_id: &str,
        role_id: &str,
    ) -> Result<Option<RoleWithPermissions>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, slug, description, is_system,
                           created_at, updated_at, deleted_at, created_by
                    FROM role
                    WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(role_id),
            )
            .await?;

        let Some(r) = row else {
            return Ok(None);
        };

        let id: String = r.get("id");
        let permissions = self.load_permissions_for_role(&id).await?;
        let is_system_int: i64 = r.get("is_system");

        Ok(Some(RoleWithPermissions {
            id,
            tenant_id: r.get("tenant_id"),
            name: r.get("name"),
            slug: r.get("slug"),
            description: r.get("description"),
            is_system: is_system_int != 0,
            permissions,
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            deleted_at: r.get("deleted_at"),
            created_by: r.get("created_by"),
        }))
    }

    async fn find_by_slug(
        &self,
        tenant_id: &str,
        slug: &str,
    ) -> Result<Option<RoleWithPermissions>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, slug, description, is_system,
                           created_at, updated_at, deleted_at, created_by
                    FROM role
                    WHERE tenant_id = ? AND slug = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(slug),
            )
            .await?;

        let Some(r) = row else {
            return Ok(None);
        };

        let id: String = r.get("id");
        let permissions = self.load_permissions_for_role(&id).await?;
        let is_system_int: i64 = r.get("is_system");

        Ok(Some(RoleWithPermissions {
            id,
            tenant_id: r.get("tenant_id"),
            name: r.get("name"),
            slug: r.get("slug"),
            description: r.get("description"),
            is_system: is_system_int != 0,
            permissions,
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            deleted_at: r.get("deleted_at"),
            created_by: r.get("created_by"),
        }))
    }

    async fn create(&self, role: &Role, permissions: &[String]) -> Result<RoleWithPermissions> {
        match &self.executor {
            SqliteExecutor::Pool(pool) => {
                let tx_mgr = SqliteTxManager { pool: pool.clone() };
                let role = role.clone();
                let permissions = permissions.to_vec();
                run_in_tx(&tx_mgr, &TransactionPolicy::default(), |stores| {
                    let role = role.clone();
                    let permissions = permissions.clone();
                    Box::pin(async move { stores.roles().create(&role, &permissions).await })
                })
                .await
            }
            SqliteExecutor::Tx(_) => {
                self.execute(
                    sqlx::query(
                        r#"
                        INSERT INTO role (
                            id, tenant_id, name, slug, description, is_system,
                            created_at, updated_at, deleted_at, created_by
                        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                        "#,
                    )
                    .bind(&role.id)
                    .bind(&role.tenant_id)
                    .bind(&role.name)
                    .bind(&role.slug)
                    .bind(&role.description)
                    .bind(if role.is_system { 1 } else { 0 })
                    .bind(&role.created_at)
                    .bind(&role.updated_at)
                    .bind(&role.deleted_at)
                    .bind(&role.created_by),
                )
                .await?;

                for perm in permissions {
                    let perm_id = Uuid::now_v7().to_string();
                    self.execute(
                        sqlx::query(
                            r#"
                            INSERT INTO role_permission (
                                id, tenant_id, role_id, permission,
                                created_at, updated_at, deleted_at, created_by
                            ) VALUES (?, ?, ?, ?, ?, ?, NULL, ?)
                            "#,
                        )
                        .bind(&perm_id)
                        .bind(&role.tenant_id)
                        .bind(&role.id)
                        .bind(perm)
                        .bind(&role.created_at)
                        .bind(&role.updated_at)
                        .bind(&role.created_by),
                    )
                    .await?;
                }

                Ok(RoleWithPermissions {
                    id: role.id.clone(),
                    tenant_id: role.tenant_id.clone(),
                    name: role.name.clone(),
                    slug: role.slug.clone(),
                    description: role.description.clone(),
                    is_system: role.is_system,
                    permissions: permissions.to_vec(),
                    created_at: role.created_at.clone(),
                    updated_at: role.updated_at.clone(),
                    deleted_at: role.deleted_at.clone(),
                    created_by: role.created_by.clone(),
                })
            }
        }
    }

    async fn set_permissions(
        &self,
        tenant_id: &str,
        role_id: &str,
        permissions: &[String],
        updated_at: &str,
    ) -> Result<()> {
        match &self.executor {
            SqliteExecutor::Pool(pool) => {
                let tx_mgr = SqliteTxManager { pool: pool.clone() };
                let tenant_id = tenant_id.to_string();
                let role_id = role_id.to_string();
                let permissions = permissions.to_vec();
                let updated_at = updated_at.to_string();
                run_in_tx(&tx_mgr, &TransactionPolicy::default(), |stores| {
                    let tenant_id = tenant_id.clone();
                    let role_id = role_id.clone();
                    let permissions = permissions.clone();
                    let updated_at = updated_at.clone();
                    Box::pin(async move {
                        stores
                            .roles()
                            .set_permissions(&tenant_id, &role_id, &permissions, &updated_at)
                            .await
                    })
                })
                .await
            }
            SqliteExecutor::Tx(_) => {
                self.execute(
                    sqlx::query(
                        r#"
                        UPDATE role_permission
                        SET deleted_at = ?, updated_at = ?
                        WHERE tenant_id = ? AND role_id = ? AND deleted_at IS NULL
                        "#,
                    )
                    .bind(updated_at)
                    .bind(updated_at)
                    .bind(tenant_id)
                    .bind(role_id),
                )
                .await?;

                for perm in permissions {
                    let perm_id = Uuid::now_v7().to_string();
                    self.execute(
                        sqlx::query(
                            r#"
                            INSERT INTO role_permission (
                                id, tenant_id, role_id, permission,
                                created_at, updated_at, deleted_at, created_by
                            ) VALUES (?, ?, ?, ?, ?, ?, NULL, NULL)
                            "#,
                        )
                        .bind(&perm_id)
                        .bind(tenant_id)
                        .bind(role_id)
                        .bind(perm)
                        .bind(updated_at)
                        .bind(updated_at),
                    )
                    .await?;
                }

                Ok(())
            }
        }
    }
}

#[async_trait]
impl UserStore for SqliteStore {
    async fn find_by_id(&self, tenant_id: &str, user_id: &str) -> Result<Option<UserRecord>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, email, password_hash, recovery_key_hash,
                           role_id, active, last_login_at, failed_attempts, locked_until,
                           recovery_failed_attempts, recovery_locked_until,
                           created_at, updated_at, deleted_at, created_by, auth_epoch
                    FROM app_user
                    WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(user_id),
            )
            .await?;

        Ok(row.map(|r| {
            let active_int: i64 = r.get("active");
            UserRecord {
                id: r.get("id"),
                tenant_id: r.get("tenant_id"),
                name: r.get("name"),
                email: r.get("email"),
                password_hash: r.get("password_hash"),
                recovery_key_hash: r.get("recovery_key_hash"),
                role_id: r.get("role_id"),
                active: active_int != 0,
                last_login_at: r.get("last_login_at"),
                failed_attempts: r.get("failed_attempts"),
                locked_until: r.get("locked_until"),
                recovery_failed_attempts: r.get("recovery_failed_attempts"),
                recovery_locked_until: r.get("recovery_locked_until"),
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
                deleted_at: r.get("deleted_at"),
                created_by: r.get("created_by"),
                auth_epoch: r.get("auth_epoch"),
            }
        }))
    }

    async fn find_by_email(&self, tenant_id: &str, email: &str) -> Result<Option<UserRecord>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, email, password_hash, recovery_key_hash,
                           role_id, active, last_login_at, failed_attempts, locked_until,
                           recovery_failed_attempts, recovery_locked_until,
                           created_at, updated_at, deleted_at, created_by, auth_epoch
                    FROM app_user
                    WHERE tenant_id = ? AND email = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(email),
            )
            .await?;

        Ok(row.map(|r| {
            let active_int: i64 = r.get("active");
            UserRecord {
                id: r.get("id"),
                tenant_id: r.get("tenant_id"),
                name: r.get("name"),
                email: r.get("email"),
                password_hash: r.get("password_hash"),
                recovery_key_hash: r.get("recovery_key_hash"),
                role_id: r.get("role_id"),
                active: active_int != 0,
                last_login_at: r.get("last_login_at"),
                failed_attempts: r.get("failed_attempts"),
                locked_until: r.get("locked_until"),
                recovery_failed_attempts: r.get("recovery_failed_attempts"),
                recovery_locked_until: r.get("recovery_locked_until"),
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
                deleted_at: r.get("deleted_at"),
                created_by: r.get("created_by"),
                auth_epoch: r.get("auth_epoch"),
            }
        }))
    }

    async fn find_with_role(&self, tenant_id: &str, user_id: &str) -> Result<Option<UserWithRole>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT u.id, u.tenant_id, u.name, u.email, u.role_id,
                           r.name AS role_name, r.slug AS role_slug,
                           u.active, u.last_login_at, u.failed_attempts, u.locked_until,
                           u.created_at, u.updated_at, u.deleted_at, u.created_by, u.auth_epoch
                    FROM app_user u
                    INNER JOIN role r ON r.id = u.role_id AND r.deleted_at IS NULL
                    WHERE u.tenant_id = ? AND u.id = ? AND u.deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(user_id),
            )
            .await?;

        let Some(r) = row else {
            return Ok(None);
        };

        let role_id: String = r.get("role_id");
        let permissions = self.load_permissions_for_role(&role_id).await?;
        let active_int: i64 = r.get("active");

        Ok(Some(UserWithRole {
            id: r.get("id"),
            tenant_id: r.get("tenant_id"),
            name: r.get("name"),
            email: r.get("email"),
            role_id,
            role_name: r.get("role_name"),
            role_slug: r.get("role_slug"),
            permissions,
            active: active_int != 0,
            last_login_at: r.get("last_login_at"),
            failed_attempts: r.get("failed_attempts"),
            locked_until: r.get("locked_until"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            deleted_at: r.get("deleted_at"),
            created_by: r.get("created_by"),
            auth_epoch: r.get("auth_epoch"),
        }))
    }

    async fn list_by_tenant(&self, tenant_id: &str) -> Result<Vec<UserWithRole>> {
        let rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT u.id, u.tenant_id, u.name, u.email, u.role_id,
                           r.name AS role_name, r.slug AS role_slug,
                           u.active, u.last_login_at, u.failed_attempts, u.locked_until,
                           u.created_at, u.updated_at, u.deleted_at, u.created_by, u.auth_epoch
                    FROM app_user u
                    INNER JOIN role r ON r.id = u.role_id AND r.deleted_at IS NULL
                    WHERE u.tenant_id = ? AND u.deleted_at IS NULL
                    ORDER BY u.created_at ASC
                    "#,
                )
                .bind(tenant_id),
            )
            .await?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let role_id: String = r.get("role_id");
            let permissions = self.load_permissions_for_role(&role_id).await?;
            let active_int: i64 = r.get("active");
            out.push(UserWithRole {
                id: r.get("id"),
                tenant_id: r.get("tenant_id"),
                name: r.get("name"),
                email: r.get("email"),
                role_id,
                role_name: r.get("role_name"),
                role_slug: r.get("role_slug"),
                permissions,
                active: active_int != 0,
                last_login_at: r.get("last_login_at"),
                failed_attempts: r.get("failed_attempts"),
                locked_until: r.get("locked_until"),
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
                deleted_at: r.get("deleted_at"),
                created_by: r.get("created_by"),
                auth_epoch: r.get("auth_epoch"),
            });
        }

        Ok(out)
    }

    async fn count_active_by_role_slug(&self, tenant_id: &str, role_slug: &str) -> Result<i64> {
        let row = self
            .fetch_one(
                sqlx::query(
                    r#"
                    SELECT COUNT(*) AS cnt
                    FROM app_user u
                    INNER JOIN role r ON r.id = u.role_id AND r.deleted_at IS NULL
                    WHERE u.tenant_id = ?
                      AND u.deleted_at IS NULL
                      AND u.active = 1
                      AND r.slug = ?
                    "#,
                )
                .bind(tenant_id)
                .bind(role_slug),
            )
            .await?;

        Ok(row.get("cnt"))
    }

    async fn count_by_tenant(&self, tenant_id: &str) -> Result<i64> {
        let row = self
            .fetch_one(
                sqlx::query(
                    r#"
                    SELECT COUNT(*) AS cnt
                    FROM app_user
                    WHERE tenant_id = ? AND deleted_at IS NULL
                    "#,
                )
                .bind(tenant_id),
            )
            .await?;

        Ok(row.get("cnt"))
    }

    async fn create(&self, user: &UserRecord) -> Result<UserWithRole> {
        self.execute(
            sqlx::query(
                r#"
                INSERT INTO app_user (
                    id, tenant_id, name, email, password_hash, recovery_key_hash,
                    role_id, active, last_login_at, failed_attempts, locked_until,
                    recovery_failed_attempts, recovery_locked_until,
                    created_at, updated_at, deleted_at, created_by, auth_epoch
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(&user.id)
            .bind(&user.tenant_id)
            .bind(&user.name)
            .bind(&user.email)
            .bind(&user.password_hash)
            .bind(&user.recovery_key_hash)
            .bind(&user.role_id)
            .bind(if user.active { 1 } else { 0 })
            .bind(&user.last_login_at)
            .bind(user.failed_attempts)
            .bind(&user.locked_until)
            .bind(user.recovery_failed_attempts)
            .bind(&user.recovery_locked_until)
            .bind(&user.created_at)
            .bind(&user.updated_at)
            .bind(&user.deleted_at)
            .bind(&user.created_by)
            .bind(user.auth_epoch),
        )
        .await?;

        self.find_with_role(&user.tenant_id, &user.id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("User {}", user.id)))
    }

    async fn update(
        &self,
        tenant_id: &str,
        user_id: &str,
        name: &str,
        email: &str,
        role_id: &str,
        updated_at: &str,
    ) -> Result<UserWithRole> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET name = ?, email = ?, role_id = ?, auth_epoch = auth_epoch + 1, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(name)
            .bind(email)
            .bind(role_id)
            .bind(updated_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        self.find_with_role(tenant_id, user_id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("User {user_id}")))
    }

    async fn set_active(
        &self,
        tenant_id: &str,
        user_id: &str,
        active: bool,
        updated_at: &str,
    ) -> Result<UserWithRole> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET active = ?, auth_epoch = auth_epoch + 1, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(if active { 1 } else { 0 })
            .bind(updated_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        self.find_with_role(tenant_id, user_id)
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("User {user_id}")))
    }

    async fn update_password(
        &self,
        tenant_id: &str,
        user_id: &str,
        password_hash: &str,
        updated_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET password_hash = ?, failed_attempts = 0, locked_until = NULL, auth_epoch = auth_epoch + 1, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(password_hash)
            .bind(updated_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        Ok(())
    }

    async fn record_login_success(
        &self,
        tenant_id: &str,
        user_id: &str,
        login_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET last_login_at = ?, failed_attempts = 0, locked_until = NULL, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(login_at)
            .bind(login_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        Ok(())
    }

    async fn increment_login_failure(
        &self,
        tenant_id: &str,
        user_id: &str,
        updated_at: &str,
    ) -> Result<i32> {
        let row = self
            .fetch_one(
                sqlx::query(
                    r#"
                    UPDATE app_user
                    SET failed_attempts = failed_attempts + 1, updated_at = ?
                    WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                    RETURNING failed_attempts
                    "#,
                )
                .bind(updated_at)
                .bind(tenant_id)
                .bind(user_id),
            )
            .await?;

        Ok(row.get("failed_attempts"))
    }

    async fn set_login_lockout(
        &self,
        tenant_id: &str,
        user_id: &str,
        locked_until: Option<&str>,
        updated_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET locked_until = ?, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(locked_until)
            .bind(updated_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        Ok(())
    }

    async fn increment_recovery_failure(
        &self,
        tenant_id: &str,
        user_id: &str,
        updated_at: &str,
    ) -> Result<i32> {
        let row = self
            .fetch_one(
                sqlx::query(
                    r#"
                    UPDATE app_user
                    SET recovery_failed_attempts = recovery_failed_attempts + 1, updated_at = ?
                    WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                    RETURNING recovery_failed_attempts
                    "#,
                )
                .bind(updated_at)
                .bind(tenant_id)
                .bind(user_id),
            )
            .await?;

        Ok(row.get("recovery_failed_attempts"))
    }

    async fn set_recovery_lockout(
        &self,
        tenant_id: &str,
        user_id: &str,
        locked_until: Option<&str>,
        updated_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET recovery_locked_until = ?, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(locked_until)
            .bind(updated_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        Ok(())
    }

    async fn update_password_and_recovery_key(
        &self,
        tenant_id: &str,
        user_id: &str,
        password_hash: &str,
        recovery_key_hash: &str,
        updated_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET password_hash = ?,
                    recovery_key_hash = ?,
                    failed_attempts = 0,
                    locked_until = NULL,
                    recovery_failed_attempts = 0,
                    recovery_locked_until = NULL,
                    auth_epoch = auth_epoch + 1,
                    updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(password_hash)
            .bind(recovery_key_hash)
            .bind(updated_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        Ok(())
    }

    async fn update_recovery_key(
        &self,
        tenant_id: &str,
        user_id: &str,
        recovery_key_hash: &str,
        updated_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET recovery_key_hash = ?,
                    recovery_failed_attempts = 0,
                    recovery_locked_until = NULL,
                    auth_epoch = auth_epoch + 1,
                    updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(recovery_key_hash)
            .bind(updated_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        Ok(())
    }

    async fn soft_delete(&self, tenant_id: &str, user_id: &str, deleted_at: &str) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE app_user
                SET deleted_at = ?, auth_epoch = auth_epoch + 1, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(user_id),
        )
        .await?;

        Ok(())
    }
}

#[async_trait]
impl AuditStore for SqliteStore {
    async fn append(&self, entry: &AuditLogEntry) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                INSERT INTO audit_log (
                    id, tenant_id, actor_user_id, action, entity_type,
                    entity_id, summary, created_at, created_by
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(&entry.id)
            .bind(&entry.tenant_id)
            .bind(&entry.actor_user_id)
            .bind(&entry.action)
            .bind(&entry.entity_type)
            .bind(&entry.entity_id)
            .bind(&entry.summary)
            .bind(&entry.created_at)
            .bind(&entry.created_by),
        )
        .await?;

        Ok(())
    }

    async fn list_by_tenant(&self, tenant_id: &str, limit: usize) -> Result<Vec<AuditLogEntry>> {
        let rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, actor_user_id, action, entity_type,
                           entity_id, summary, created_at, created_by
                    FROM audit_log
                    WHERE tenant_id = ?
                    ORDER BY created_at DESC
                    LIMIT ?
                    "#,
                )
                .bind(tenant_id)
                .bind(i64::try_from(limit).unwrap_or(100)),
            )
            .await?;

        Ok(rows
            .into_iter()
            .map(|r| AuditLogEntry {
                id: r.get("id"),
                tenant_id: r.get("tenant_id"),
                actor_user_id: r.get("actor_user_id"),
                action: r.get("action"),
                entity_type: r.get("entity_type"),
                entity_id: r.get("entity_id"),
                summary: r.get("summary"),
                created_at: r.get("created_at"),
                created_by: r.get("created_by"),
            })
            .collect())
    }
}

fn row_to_customer(r: &sqlx::sqlite::SqliteRow) -> Result<Customer> {
    let person_type_str: String = r.get("person_type");
    let person_type = person_type_str.parse().map_err(CoreError::Database)?;
    let doc_type_str: String = r.get("document_type");
    let document_type = doc_type_str.parse().map_err(CoreError::Database)?;
    let active_int: i64 = r.get("active");
    let is_customer_int: i64 = r.get("is_customer");
    let is_supplier_int: i64 = r.get("is_supplier");
    Ok(Customer {
        id: r.get("id"),
        tenant_id: r.get("tenant_id"),
        person_type,
        name: r.get("name"),
        trade_name: r.get("trade_name"),
        document_type,
        document_number: r.get("document_number"),
        state_registration: r.get("state_registration"),
        municipal_registration: r.get("municipal_registration"),
        notes: r.get("notes"),
        active: active_int != 0,
        is_customer: is_customer_int != 0,
        is_supplier: is_supplier_int != 0,
        search_text: r.get("search_text"),
        name_sort: r.get("name_sort"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        deleted_at: r.get("deleted_at"),
        created_by: r.get("created_by"),
    })
}

#[async_trait]
impl CustomerStore for SqliteStore {
    async fn find_by_id(&self, tenant_id: &str, id: &str) -> Result<Option<CustomerWithDetails>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, person_type, name, trade_name, document_type,
                           document_number, state_registration, municipal_registration, notes,
                           active, is_customer, is_supplier, search_text, name_sort,
                           created_at, updated_at, deleted_at, created_by
                    FROM customer
                    WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(id),
            )
            .await?;

        let customer = match row {
            Some(ref r) => row_to_customer(r)?,
            None => return Ok(None),
        };

        let contact_rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, customer_id, name, email, phone, role, is_primary,
                           created_at, updated_at, deleted_at, created_by
                    FROM customer_contact
                    WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL
                    ORDER BY is_primary DESC, name ASC
                    "#,
                )
                .bind(tenant_id)
                .bind(id),
            )
            .await?;

        let contacts = contact_rows
            .into_iter()
            .map(|r| {
                let is_primary_int: i64 = r.get("is_primary");
                CustomerContact {
                    id: r.get("id"),
                    tenant_id: r.get("tenant_id"),
                    customer_id: r.get("customer_id"),
                    name: r.get("name"),
                    email: r.get("email"),
                    phone: r.get("phone"),
                    role: r.get("role"),
                    is_primary: is_primary_int != 0,
                    created_at: r.get("created_at"),
                    updated_at: r.get("updated_at"),
                    deleted_at: r.get("deleted_at"),
                    created_by: r.get("created_by"),
                }
            })
            .collect();

        let address_rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, customer_id, label, street, number, complement,
                           neighborhood, city, state, postal_code, country, is_primary,
                           created_at, updated_at, deleted_at, created_by
                    FROM customer_address
                    WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL
                    ORDER BY is_primary DESC, label ASC
                    "#,
                )
                .bind(tenant_id)
                .bind(id),
            )
            .await?;

        let addresses = address_rows
            .into_iter()
            .map(|r| {
                let is_primary_int: i64 = r.get("is_primary");
                CustomerAddress {
                    id: r.get("id"),
                    tenant_id: r.get("tenant_id"),
                    customer_id: r.get("customer_id"),
                    label: r.get("label"),
                    street: r.get("street"),
                    number: r.get("number"),
                    complement: r.get("complement"),
                    neighborhood: r.get("neighborhood"),
                    city: r.get("city"),
                    state: r.get("state"),
                    postal_code: r.get("postal_code"),
                    country: r.get("country"),
                    is_primary: is_primary_int != 0,
                    created_at: r.get("created_at"),
                    updated_at: r.get("updated_at"),
                    deleted_at: r.get("deleted_at"),
                    created_by: r.get("created_by"),
                }
            })
            .collect();

        let cat_rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT category
                    FROM customer_supplier_category
                    WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL
                    ORDER BY category ASC
                    "#,
                )
                .bind(tenant_id)
                .bind(id),
            )
            .await?;

        let mut supplier_categories = Vec::with_capacity(cat_rows.len());
        for r in cat_rows {
            let cat_str: String = r.get("category");
            let cat: eventrent_core::domain::SupplierCategory =
                cat_str.parse().map_err(CoreError::Database)?;
            supplier_categories.push(cat);
        }

        Ok(Some(CustomerWithDetails {
            customer,
            contacts,
            addresses,
            supplier_categories,
        }))
    }

    async fn find_by_document(
        &self,
        tenant_id: &str,
        document_type: DocumentType,
        document_number: &str,
    ) -> Result<Option<Customer>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, person_type, name, trade_name, document_type,
                           document_number, state_registration, municipal_registration, notes,
                           active, is_customer, is_supplier, search_text, name_sort,
                           created_at, updated_at, deleted_at, created_by
                    FROM customer
                    WHERE tenant_id = ? AND document_type = ? AND document_number = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(document_type.as_str())
                .bind(document_number),
            )
            .await?;

        row.as_ref().map(row_to_customer).transpose()
    }

    async fn list(&self, tenant_id: &str, filter: &CustomerFilter) -> Result<CustomerPage> {
        let limit = filter.limit.unwrap_or(50).clamp(1, 100);
        let fetch_limit = (limit + 1) as i64;

        let cursor_data = filter
            .cursor
            .as_deref()
            .map(CustomerCursor::decode)
            .transpose()?;

        let mut sql = String::from(
            r#"
            SELECT id, tenant_id, person_type, name, trade_name, document_type,
                   document_number, state_registration, municipal_registration, notes,
                   active, is_customer, is_supplier, search_text, name_sort,
                   created_at, updated_at, deleted_at, created_by
            FROM customer
            WHERE tenant_id = ? AND deleted_at IS NULL
            "#,
        );

        match filter.role_filter {
            eventrent_core::domain::CustomerRoleFilter::Customer => {
                sql.push_str(" AND is_customer = 1");
            }
            eventrent_core::domain::CustomerRoleFilter::Supplier => {
                sql.push_str(" AND is_supplier = 1");
            }
            eventrent_core::domain::CustomerRoleFilter::Both => {
                sql.push_str(" AND is_customer = 1 AND is_supplier = 1");
            }
            eventrent_core::domain::CustomerRoleFilter::All => {}
        }

        if let Some(pt) = filter.person_type {
            sql.push_str(" AND person_type = '");
            sql.push_str(&pt.to_string());
            sql.push('\'');
        }

        let query_words: Vec<String> = filter
            .query
            .as_deref()
            .map(|q| {
                normalize_for_search(q)
                    .split_whitespace()
                    .map(|w| format!("%{w}%"))
                    .collect()
            })
            .unwrap_or_default();

        for _ in &query_words {
            sql.push_str(" AND search_text LIKE ?");
        }

        if cursor_data.is_some() {
            sql.push_str(" AND (name_sort > ? OR (name_sort = ? AND id > ?))");
        }

        sql.push_str(" ORDER BY name_sort ASC, id ASC LIMIT ?");

        let mut query = sqlx::query(&sql).bind(tenant_id);

        for word_pattern in &query_words {
            query = query.bind(word_pattern);
        }

        if let Some(ref c) = cursor_data {
            query = query.bind(&c.name_sort).bind(&c.name_sort).bind(&c.id);
        }

        query = query.bind(fetch_limit);

        let rows = self.fetch_all(query).await?;

        let mut items = Vec::new();
        for r in &rows {
            items.push(row_to_customer(r)?);
        }

        let has_more = items.len() > limit as usize;
        if has_more {
            items.pop();
        }

        let next_cursor = if has_more {
            items
                .last()
                .map(|last| CustomerCursor::new(&last.name_sort, &last.id).encode())
        } else {
            None
        };

        Ok(CustomerPage {
            items,
            next_cursor,
            has_more,
            total_count: None,
        })
    }

    async fn create(
        &self,
        customer: &Customer,
        contacts: &[CustomerContact],
        addresses: &[CustomerAddress],
        supplier_categories: &[eventrent_core::domain::SupplierCategory],
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                INSERT INTO customer (
                    id, tenant_id, person_type, name, trade_name, document_type,
                    document_number, state_registration, municipal_registration, notes,
                    active, is_customer, is_supplier, search_text, name_sort,
                    created_at, updated_at, deleted_at, created_by
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(&customer.id)
            .bind(&customer.tenant_id)
            .bind(customer.person_type.to_string())
            .bind(&customer.name)
            .bind(&customer.trade_name)
            .bind(customer.document_type.as_str())
            .bind(&customer.document_number)
            .bind(&customer.state_registration)
            .bind(&customer.municipal_registration)
            .bind(&customer.notes)
            .bind(if customer.active { 1i64 } else { 0i64 })
            .bind(if customer.is_customer { 1i64 } else { 0i64 })
            .bind(if customer.is_supplier { 1i64 } else { 0i64 })
            .bind(&customer.search_text)
            .bind(&customer.name_sort)
            .bind(&customer.created_at)
            .bind(&customer.updated_at)
            .bind(&customer.deleted_at)
            .bind(&customer.created_by),
        )
        .await?;

        for c in contacts {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO customer_contact (
                        id, tenant_id, customer_id, name, email, phone, role, is_primary,
                        created_at, updated_at, deleted_at, created_by
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    "#,
                )
                .bind(&c.id)
                .bind(&c.tenant_id)
                .bind(&c.customer_id)
                .bind(&c.name)
                .bind(&c.email)
                .bind(&c.phone)
                .bind(&c.role)
                .bind(if c.is_primary { 1i64 } else { 0i64 })
                .bind(&c.created_at)
                .bind(&c.updated_at)
                .bind(&c.deleted_at)
                .bind(&c.created_by),
            )
            .await?;
        }

        for a in addresses {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO customer_address (
                        id, tenant_id, customer_id, label, street, number, complement,
                        neighborhood, city, state, postal_code, country, is_primary,
                        created_at, updated_at, deleted_at, created_by
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    "#,
                )
                .bind(&a.id)
                .bind(&a.tenant_id)
                .bind(&a.customer_id)
                .bind(&a.label)
                .bind(&a.street)
                .bind(&a.number)
                .bind(&a.complement)
                .bind(&a.neighborhood)
                .bind(&a.city)
                .bind(&a.state)
                .bind(&a.postal_code)
                .bind(&a.country)
                .bind(if a.is_primary { 1i64 } else { 0i64 })
                .bind(&a.created_at)
                .bind(&a.updated_at)
                .bind(&a.deleted_at)
                .bind(&a.created_by),
            )
            .await?;
        }

        for cat in supplier_categories {
            let cat_id = Uuid::now_v7().to_string();
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO customer_supplier_category (
                        id, tenant_id, customer_id, category, created_at, updated_at, deleted_at, created_by
                    ) VALUES (?, ?, ?, ?, ?, ?, NULL, ?)
                    "#,
                )
                .bind(&cat_id)
                .bind(&customer.tenant_id)
                .bind(&customer.id)
                .bind(cat.as_str())
                .bind(&customer.created_at)
                .bind(&customer.updated_at)
                .bind(&customer.created_by),
            )
            .await?;
        }

        Ok(())
    }

    async fn update(
        &self,
        customer: &Customer,
        contacts: &[CustomerContact],
        addresses: &[CustomerAddress],
        supplier_categories: &[eventrent_core::domain::SupplierCategory],
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE customer
                SET person_type = ?, name = ?, trade_name = ?, document_type = ?, document_number = ?,
                    state_registration = ?, municipal_registration = ?, notes = ?,
                    active = ?, is_customer = ?, is_supplier = ?, search_text = ?, name_sort = ?, updated_at = ?
                WHERE id = ? AND tenant_id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(customer.person_type.to_string())
            .bind(&customer.name)
            .bind(&customer.trade_name)
            .bind(customer.document_type.as_str())
            .bind(&customer.document_number)
            .bind(&customer.state_registration)
            .bind(&customer.municipal_registration)
            .bind(&customer.notes)
            .bind(if customer.active { 1i64 } else { 0i64 })
            .bind(if customer.is_customer { 1i64 } else { 0i64 })
            .bind(if customer.is_supplier { 1i64 } else { 0i64 })
            .bind(&customer.search_text)
            .bind(&customer.name_sort)
            .bind(&customer.updated_at)
            .bind(&customer.id)
            .bind(&customer.tenant_id),
        )
        .await?;

        // Limpa flag primária temporariamente para permitir troca de principal sem violar índice único parcial
        self.execute(
            sqlx::query(
                "UPDATE customer_contact SET is_primary = 0 WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
            )
            .bind(&customer.tenant_id)
            .bind(&customer.id),
        )
        .await?;

        // Exclusão lógica (soft delete) dos contatos removidos
        if !contacts.is_empty() {
            let placeholders = vec!["?"; contacts.len()].join(", ");
            let sql_soft_del = format!(
                "UPDATE customer_contact SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL AND id NOT IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql_soft_del)
                .bind(&customer.updated_at)
                .bind(&customer.updated_at)
                .bind(&customer.tenant_id)
                .bind(&customer.id);
            for c in contacts {
                q = q.bind(&c.id);
            }
            self.execute(q).await?;
        }

        // Upsert preservando IDs existentes
        for c in contacts {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO customer_contact (
                        id, tenant_id, customer_id, name, email, phone, role, is_primary,
                        created_at, updated_at, deleted_at, created_by
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(id) DO UPDATE SET
                        name = excluded.name,
                        email = excluded.email,
                        phone = excluded.phone,
                        role = excluded.role,
                        is_primary = excluded.is_primary,
                        updated_at = excluded.updated_at,
                        deleted_at = NULL
                    WHERE customer_contact.tenant_id = excluded.tenant_id
                      AND customer_contact.customer_id = excluded.customer_id
                    "#,
                )
                .bind(&c.id)
                .bind(&c.tenant_id)
                .bind(&c.customer_id)
                .bind(&c.name)
                .bind(&c.email)
                .bind(&c.phone)
                .bind(&c.role)
                .bind(if c.is_primary { 1i64 } else { 0i64 })
                .bind(&c.created_at)
                .bind(&c.updated_at)
                .bind(&c.deleted_at)
                .bind(&c.created_by),
            )
            .await?;
        }

        self.execute(
            sqlx::query(
                "UPDATE customer_address SET is_primary = 0 WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
            )
            .bind(&customer.tenant_id)
            .bind(&customer.id),
        )
        .await?;

        if !addresses.is_empty() {
            let placeholders = vec!["?"; addresses.len()].join(", ");
            let sql_soft_del = format!(
                "UPDATE customer_address SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL AND id NOT IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql_soft_del)
                .bind(&customer.updated_at)
                .bind(&customer.updated_at)
                .bind(&customer.tenant_id)
                .bind(&customer.id);
            for a in addresses {
                q = q.bind(&a.id);
            }
            self.execute(q).await?;
        } else {
            self.execute(
                sqlx::query(
                    "UPDATE customer_address SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
                )
                .bind(&customer.updated_at)
                .bind(&customer.updated_at)
                .bind(&customer.tenant_id)
                .bind(&customer.id),
            )
            .await?;
        }

        for a in addresses {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO customer_address (
                        id, tenant_id, customer_id, label, street, number, complement,
                        neighborhood, city, state, postal_code, country, is_primary,
                        created_at, updated_at, deleted_at, created_by
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(id) DO UPDATE SET
                        label = excluded.label,
                        street = excluded.street,
                        number = excluded.number,
                        complement = excluded.complement,
                        neighborhood = excluded.neighborhood,
                        city = excluded.city,
                        state = excluded.state,
                        postal_code = excluded.postal_code,
                        country = excluded.country,
                        is_primary = excluded.is_primary,
                        updated_at = excluded.updated_at,
                        deleted_at = NULL
                    WHERE customer_address.tenant_id = excluded.tenant_id
                      AND customer_address.customer_id = excluded.customer_id
                    "#,
                )
                .bind(&a.id)
                .bind(&a.tenant_id)
                .bind(&a.customer_id)
                .bind(&a.label)
                .bind(&a.street)
                .bind(&a.number)
                .bind(&a.complement)
                .bind(&a.neighborhood)
                .bind(&a.city)
                .bind(&a.state)
                .bind(&a.postal_code)
                .bind(&a.country)
                .bind(if a.is_primary { 1i64 } else { 0i64 })
                .bind(&a.created_at)
                .bind(&a.updated_at)
                .bind(&a.deleted_at)
                .bind(&a.created_by),
            )
            .await?;
        }

        // Sincroniza categorias de fornecedor sem colidir com idx_customer_supplier_category_active
        if !supplier_categories.is_empty() {
            let placeholders = vec!["?"; supplier_categories.len()].join(", ");
            let sql_soft_del = format!(
                "UPDATE customer_supplier_category SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL AND category NOT IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql_soft_del)
                .bind(&customer.updated_at)
                .bind(&customer.updated_at)
                .bind(&customer.tenant_id)
                .bind(&customer.id);
            for cat in supplier_categories {
                q = q.bind(cat.as_str());
            }
            self.execute(q).await?;
        } else {
            self.execute(
                sqlx::query(
                    "UPDATE customer_supplier_category SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
                )
                .bind(&customer.updated_at)
                .bind(&customer.updated_at)
                .bind(&customer.tenant_id)
                .bind(&customer.id),
            )
            .await?;
        }

        let active_cat_rows = self
            .fetch_all(
                sqlx::query(
                    "SELECT category FROM customer_supplier_category WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
                )
                .bind(&customer.tenant_id)
                .bind(&customer.id),
            )
            .await?;
        let active_cats: std::collections::HashSet<String> = active_cat_rows
            .into_iter()
            .map(|r| r.get::<String, _>("category"))
            .collect();

        for cat in supplier_categories {
            if !active_cats.contains(cat.as_str()) {
                let cat_id = Uuid::now_v7().to_string();
                self.execute(
                    sqlx::query(
                        r#"
                        INSERT INTO customer_supplier_category (
                            id, tenant_id, customer_id, category, created_at, updated_at, deleted_at, created_by
                        ) VALUES (?, ?, ?, ?, ?, ?, NULL, ?)
                        "#,
                    )
                    .bind(&cat_id)
                    .bind(&customer.tenant_id)
                    .bind(&customer.id)
                    .bind(cat.as_str())
                    .bind(&customer.updated_at)
                    .bind(&customer.updated_at)
                    .bind(&customer.created_by),
                )
                .await?;
            }
        }

        Ok(())
    }

    async fn set_active(
        &self,
        tenant_id: &str,
        id: &str,
        active: bool,
        updated_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                "UPDATE customer SET active = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
            )
            .bind(if active { 1i64 } else { 0i64 })
            .bind(updated_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;
        Ok(())
    }

    async fn soft_delete(&self, tenant_id: &str, id: &str, deleted_at: &str) -> Result<()> {
        self.execute(
            sqlx::query(
                "UPDATE customer SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;

        self.execute(
            sqlx::query(
                "UPDATE customer_contact SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;

        self.execute(
            sqlx::query(
                "UPDATE customer_address SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;

        self.execute(
            sqlx::query(
                "UPDATE customer_supplier_category SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND customer_id = ? AND deleted_at IS NULL",
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;

        Ok(())
    }

    async fn count_active(&self, tenant_id: &str) -> Result<u64> {
        let row = self
            .fetch_one(
                sqlx::query(
                    "SELECT COUNT(*) as count FROM customer WHERE tenant_id = ? AND deleted_at IS NULL",
                )
                .bind(tenant_id),
            )
            .await?;
        let count: i64 = row.get("count");
        Ok(count as u64)
    }
}

fn row_to_venue(r: &sqlx::sqlite::SqliteRow) -> Venue {
    let active_int: i64 = r.get("active");
    Venue {
        id: r.get("id"),
        tenant_id: r.get("tenant_id"),
        name: r.get("name"),
        street: r.get("street"),
        number: r.get("number"),
        complement: r.get("complement"),
        neighborhood: r.get("neighborhood"),
        city: r.get("city"),
        state: r.get("state"),
        postal_code: r.get("postal_code"),
        country: r.get("country"),
        parking_notes: r.get("parking_notes"),
        loading_dock_notes: r.get("loading_dock_notes"),
        access_hours: r.get("access_hours"),
        internal_transfer_minutes: r.get("internal_transfer_minutes"),
        notes: r.get("notes"),
        active: active_int != 0,
        search_text: r.get("search_text"),
        name_sort: r.get("name_sort"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        deleted_at: r.get("deleted_at"),
        created_by: r.get("created_by"),
    }
}

fn row_to_venue_space(r: &sqlx::sqlite::SqliteRow) -> VenueSpace {
    let active_int: i64 = r.get("active");
    VenueSpace {
        id: r.get("id"),
        tenant_id: r.get("tenant_id"),
        venue_id: r.get("venue_id"),
        name: r.get("name"),
        name_normalized: r.get("name_normalized"),
        capacity_people: r.get("capacity_people"),
        area_sqm: r.get("area_sqm"),
        ceiling_height_m: r.get("ceiling_height_m"),
        power_available: r.get("power_available"),
        loading_access: r.get("loading_access"),
        rigging_points: r.get("rigging_points"),
        acoustics_notes: r.get("acoustics_notes"),
        setup_hours_notes: r.get("setup_hours_notes"),
        noise_restrictions_notes: r.get("noise_restrictions_notes"),
        load_dimensions_notes: r.get("load_dimensions_notes"),
        notes: r.get("notes"),
        active: active_int != 0,
        sort_order: r.get("sort_order"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        deleted_at: r.get("deleted_at"),
        created_by: r.get("created_by"),
    }
}

fn row_to_venue_contact(r: &sqlx::sqlite::SqliteRow) -> VenueContact {
    let is_primary_int: i64 = r.get("is_primary");
    VenueContact {
        id: r.get("id"),
        tenant_id: r.get("tenant_id"),
        venue_id: r.get("venue_id"),
        name: r.get("name"),
        email: r.get("email"),
        phone: r.get("phone"),
        role: r.get("role"),
        is_primary: is_primary_int != 0,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        deleted_at: r.get("deleted_at"),
        created_by: r.get("created_by"),
    }
}

#[async_trait]
impl VenueStore for SqliteStore {
    async fn find_by_id(&self, tenant_id: &str, id: &str) -> Result<Option<VenueWithDetails>> {
        let row = self
            .fetch_optional(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, name, street, number, complement, neighborhood,
                           city, state, postal_code, country, parking_notes, loading_dock_notes,
                           access_hours, internal_transfer_minutes, notes, active, search_text, name_sort,
                           created_at, updated_at, deleted_at, created_by
                    FROM venue
                    WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                    LIMIT 1
                    "#,
                )
                .bind(tenant_id)
                .bind(id),
            )
            .await?;

        let venue = match row {
            Some(ref r) => row_to_venue(r),
            None => return Ok(None),
        };

        let space_rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, venue_id, name, name_normalized, capacity_people,
                           area_sqm, ceiling_height_m, power_available, loading_access,
                           rigging_points, acoustics_notes, setup_hours_notes,
                           noise_restrictions_notes, load_dimensions_notes, notes,
                           active, sort_order, created_at, updated_at, deleted_at, created_by
                    FROM venue_space
                    WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL
                    ORDER BY sort_order ASC, name ASC
                    "#,
                )
                .bind(tenant_id)
                .bind(id),
            )
            .await?;

        let spaces = space_rows.iter().map(row_to_venue_space).collect();

        let contact_rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT id, tenant_id, venue_id, name, email, phone, role, is_primary,
                           created_at, updated_at, deleted_at, created_by
                    FROM venue_contact
                    WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL
                    ORDER BY is_primary DESC, name ASC
                    "#,
                )
                .bind(tenant_id)
                .bind(id),
            )
            .await?;

        let contacts = contact_rows.iter().map(row_to_venue_contact).collect();

        Ok(Some(VenueWithDetails {
            venue,
            spaces,
            contacts,
        }))
    }

    async fn list(&self, tenant_id: &str, filter: &VenueFilter) -> Result<VenuePage> {
        let limit = filter.limit.unwrap_or(50).clamp(1, 100) as i64;
        let fetch_limit = limit + 1;

        let cursor = match filter.cursor {
            Some(ref c) => Some(VenueCursor::decode(c)?),
            None => None,
        };

        let search_pattern = filter.query.as_ref().map(|q| {
            let escaped = q
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{escaped}%")
        });

        let mut sql = String::from(
            r#"
            SELECT v.id, v.tenant_id, v.name, v.street, v.number, v.complement, v.neighborhood,
                   v.city, v.state, v.postal_code, v.country, v.parking_notes, v.loading_dock_notes,
                   v.access_hours, v.internal_transfer_minutes, v.notes, v.active, v.search_text, v.name_sort,
                   v.created_at, v.updated_at, v.deleted_at, v.created_by,
                   (SELECT COUNT(*) FROM venue_space vs
                    WHERE vs.tenant_id = v.tenant_id AND vs.venue_id = v.id AND vs.deleted_at IS NULL) AS spaces_count
            FROM venue v
            WHERE v.tenant_id = ? AND v.deleted_at IS NULL
            "#,
        );

        if filter.active_only == Some(true) {
            sql.push_str(" AND v.active = 1 ");
        } else if filter.active_only == Some(false) {
            sql.push_str(" AND v.active = 0 ");
        }
        if search_pattern.is_some() {
            sql.push_str(" AND v.search_text LIKE ? ESCAPE '\\' ");
        }
        if cursor.is_some() {
            sql.push_str(" AND (v.name_sort > ? OR (v.name_sort = ? AND v.id > ?)) ");
        }
        sql.push_str(" ORDER BY v.name_sort ASC, v.id ASC LIMIT ? ");

        let mut q = sqlx::query(&sql).bind(tenant_id);
        if let Some(ref pat) = search_pattern {
            q = q.bind(pat);
        }
        if let Some(ref cur) = cursor {
            q = q.bind(&cur.name_sort).bind(&cur.name_sort).bind(&cur.id);
        }
        q = q.bind(fetch_limit);

        let rows = self.fetch_all(q).await?;
        let has_more = rows.len() as i64 > limit;
        let items: Vec<VenueListItem> = rows
            .into_iter()
            .take(limit as usize)
            .map(|r| {
                let spaces_count: i64 = r.get("spaces_count");
                VenueListItem {
                    venue: row_to_venue(&r),
                    spaces_count: spaces_count as u64,
                }
            })
            .collect();

        let next_cursor = if has_more {
            items
                .last()
                .map(|last| VenueCursor::new(&last.venue.name_sort, &last.venue.id).encode())
        } else {
            None
        };

        let mut count_sql = String::from(
            "SELECT COUNT(*) as total FROM venue WHERE tenant_id = ? AND deleted_at IS NULL",
        );
        if filter.active_only == Some(true) {
            count_sql.push_str(" AND active = 1 ");
        } else if filter.active_only == Some(false) {
            count_sql.push_str(" AND active = 0 ");
        }
        if search_pattern.is_some() {
            count_sql.push_str(" AND search_text LIKE ? ESCAPE '\\' ");
        }
        let mut cq = sqlx::query(&count_sql).bind(tenant_id);
        if let Some(ref pat) = search_pattern {
            cq = cq.bind(pat);
        }
        let count_row = self.fetch_one(cq).await?;
        let total_count: i64 = count_row.get("total");

        Ok(VenuePage {
            items,
            next_cursor,
            has_more,
            total_count: Some(total_count as u64),
        })
    }

    async fn exists_by_name_and_city(
        &self,
        tenant_id: &str,
        name_normalized: &str,
        city_normalized: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<bool> {
        let rows = self
            .fetch_all(
                sqlx::query(
                    r#"
                    SELECT id, name, city
                    FROM venue
                    WHERE tenant_id = ? AND deleted_at IS NULL
                    "#,
                )
                .bind(tenant_id),
            )
            .await?;

        for row in rows {
            let id: String = row.get("id");
            if exclude_id == Some(id.as_str()) {
                continue;
            }
            let row_name: String = row.get("name");
            if normalize_for_search(&row_name) != name_normalized {
                continue;
            }
            let row_city: Option<String> = row.get("city");
            let row_city_norm = row_city
                .as_deref()
                .map(normalize_for_search)
                .filter(|s| !s.is_empty());
            if row_city_norm.as_deref() == city_normalized {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn create(
        &self,
        venue: &Venue,
        spaces: &[VenueSpace],
        contacts: &[VenueContact],
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                INSERT INTO venue (
                    id, tenant_id, name, street, number, complement, neighborhood, city, state,
                    postal_code, country, parking_notes, loading_dock_notes, access_hours,
                    internal_transfer_minutes, notes, active, search_text, name_sort,
                    created_at, updated_at, deleted_at, created_by
                )
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(&venue.id)
            .bind(&venue.tenant_id)
            .bind(&venue.name)
            .bind(&venue.street)
            .bind(&venue.number)
            .bind(&venue.complement)
            .bind(&venue.neighborhood)
            .bind(&venue.city)
            .bind(&venue.state)
            .bind(&venue.postal_code)
            .bind(&venue.country)
            .bind(&venue.parking_notes)
            .bind(&venue.loading_dock_notes)
            .bind(&venue.access_hours)
            .bind(venue.internal_transfer_minutes)
            .bind(&venue.notes)
            .bind(if venue.active { 1 } else { 0 })
            .bind(&venue.search_text)
            .bind(&venue.name_sort)
            .bind(&venue.created_at)
            .bind(&venue.updated_at)
            .bind(&venue.deleted_at)
            .bind(&venue.created_by),
        )
        .await?;

        for sp in spaces {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO venue_space (
                        id, tenant_id, venue_id, name, name_normalized, capacity_people, area_sqm,
                        ceiling_height_m, power_available, loading_access, rigging_points,
                        acoustics_notes, setup_hours_notes, noise_restrictions_notes,
                        load_dimensions_notes, notes, active, sort_order,
                        created_at, updated_at, deleted_at, created_by
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    "#,
                )
                .bind(&sp.id)
                .bind(&sp.tenant_id)
                .bind(&sp.venue_id)
                .bind(&sp.name)
                .bind(&sp.name_normalized)
                .bind(sp.capacity_people)
                .bind(sp.area_sqm)
                .bind(sp.ceiling_height_m)
                .bind(&sp.power_available)
                .bind(&sp.loading_access)
                .bind(&sp.rigging_points)
                .bind(&sp.acoustics_notes)
                .bind(&sp.setup_hours_notes)
                .bind(&sp.noise_restrictions_notes)
                .bind(&sp.load_dimensions_notes)
                .bind(&sp.notes)
                .bind(if sp.active { 1 } else { 0 })
                .bind(sp.sort_order)
                .bind(&sp.created_at)
                .bind(&sp.updated_at)
                .bind(&sp.deleted_at)
                .bind(&sp.created_by),
            )
            .await?;
        }

        for ct in contacts {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO venue_contact (
                        id, tenant_id, venue_id, name, email, phone, role, is_primary,
                        created_at, updated_at, deleted_at, created_by
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    "#,
                )
                .bind(&ct.id)
                .bind(&ct.tenant_id)
                .bind(&ct.venue_id)
                .bind(&ct.name)
                .bind(&ct.email)
                .bind(&ct.phone)
                .bind(&ct.role)
                .bind(if ct.is_primary { 1 } else { 0 })
                .bind(&ct.created_at)
                .bind(&ct.updated_at)
                .bind(&ct.deleted_at)
                .bind(&ct.created_by),
            )
            .await?;
        }

        Ok(())
    }

    async fn update(
        &self,
        venue: &Venue,
        spaces: &[VenueSpace],
        contacts: &[VenueContact],
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                UPDATE venue
                SET name = ?, street = ?, number = ?, complement = ?, neighborhood = ?,
                    city = ?, state = ?, postal_code = ?, country = ?, parking_notes = ?,
                    loading_dock_notes = ?, access_hours = ?, internal_transfer_minutes = ?,
                    notes = ?, active = ?, search_text = ?, name_sort = ?, updated_at = ?
                WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL
                "#,
            )
            .bind(&venue.name)
            .bind(&venue.street)
            .bind(&venue.number)
            .bind(&venue.complement)
            .bind(&venue.neighborhood)
            .bind(&venue.city)
            .bind(&venue.state)
            .bind(&venue.postal_code)
            .bind(&venue.country)
            .bind(&venue.parking_notes)
            .bind(&venue.loading_dock_notes)
            .bind(&venue.access_hours)
            .bind(venue.internal_transfer_minutes)
            .bind(&venue.notes)
            .bind(if venue.active { 1 } else { 0 })
            .bind(&venue.search_text)
            .bind(&venue.name_sort)
            .bind(&venue.updated_at)
            .bind(&venue.tenant_id)
            .bind(&venue.id),
        )
        .await?;

        // Soft-delete espaços removidos antes do upsert para liberar idx_venue_space_name_active
        if !spaces.is_empty() {
            let placeholders = vec!["?"; spaces.len()].join(", ");
            let sql_soft_del = format!(
                "UPDATE venue_space SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL AND id NOT IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql_soft_del)
                .bind(&venue.updated_at)
                .bind(&venue.updated_at)
                .bind(&venue.tenant_id)
                .bind(&venue.id);
            for sp in spaces {
                q = q.bind(&sp.id);
            }
            self.execute(q).await?;
        } else {
            self.execute(
                sqlx::query(
                    "UPDATE venue_space SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL",
                )
                .bind(&venue.updated_at)
                .bind(&venue.updated_at)
                .bind(&venue.tenant_id)
                .bind(&venue.id),
            )
            .await?;
        }

        for sp in spaces {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO venue_space (
                        id, tenant_id, venue_id, name, name_normalized, capacity_people, area_sqm,
                        ceiling_height_m, power_available, loading_access, rigging_points,
                        acoustics_notes, setup_hours_notes, noise_restrictions_notes,
                        load_dimensions_notes, notes, active, sort_order,
                        created_at, updated_at, deleted_at, created_by
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(id) DO UPDATE SET
                        name = excluded.name,
                        name_normalized = excluded.name_normalized,
                        capacity_people = excluded.capacity_people,
                        area_sqm = excluded.area_sqm,
                        ceiling_height_m = excluded.ceiling_height_m,
                        power_available = excluded.power_available,
                        loading_access = excluded.loading_access,
                        rigging_points = excluded.rigging_points,
                        acoustics_notes = excluded.acoustics_notes,
                        setup_hours_notes = excluded.setup_hours_notes,
                        noise_restrictions_notes = excluded.noise_restrictions_notes,
                        load_dimensions_notes = excluded.load_dimensions_notes,
                        notes = excluded.notes,
                        active = excluded.active,
                        sort_order = excluded.sort_order,
                        updated_at = excluded.updated_at,
                        deleted_at = NULL
                    "#,
                )
                .bind(&sp.id)
                .bind(&sp.tenant_id)
                .bind(&sp.venue_id)
                .bind(&sp.name)
                .bind(&sp.name_normalized)
                .bind(sp.capacity_people)
                .bind(sp.area_sqm)
                .bind(sp.ceiling_height_m)
                .bind(&sp.power_available)
                .bind(&sp.loading_access)
                .bind(&sp.rigging_points)
                .bind(&sp.acoustics_notes)
                .bind(&sp.setup_hours_notes)
                .bind(&sp.noise_restrictions_notes)
                .bind(&sp.load_dimensions_notes)
                .bind(&sp.notes)
                .bind(if sp.active { 1 } else { 0 })
                .bind(sp.sort_order)
                .bind(&sp.created_at)
                .bind(&sp.updated_at)
                .bind(&sp.deleted_at)
                .bind(&sp.created_by),
            )
            .await?;
        }

        // Reseta is_primary antes de sincronizar contatos para evitar colisão em idx_venue_contact_primary_active
        self.execute(
            sqlx::query(
                "UPDATE venue_contact SET is_primary = 0 WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL",
            )
            .bind(&venue.tenant_id)
            .bind(&venue.id),
        )
        .await?;

        if !contacts.is_empty() {
            let placeholders = vec!["?"; contacts.len()].join(", ");
            let sql_soft_del = format!(
                "UPDATE venue_contact SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL AND id NOT IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql_soft_del)
                .bind(&venue.updated_at)
                .bind(&venue.updated_at)
                .bind(&venue.tenant_id)
                .bind(&venue.id);
            for ct in contacts {
                q = q.bind(&ct.id);
            }
            self.execute(q).await?;
        } else {
            self.execute(
                sqlx::query(
                    "UPDATE venue_contact SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL",
                )
                .bind(&venue.updated_at)
                .bind(&venue.updated_at)
                .bind(&venue.tenant_id)
                .bind(&venue.id),
            )
            .await?;
        }

        for ct in contacts {
            self.execute(
                sqlx::query(
                    r#"
                    INSERT INTO venue_contact (
                        id, tenant_id, venue_id, name, email, phone, role, is_primary,
                        created_at, updated_at, deleted_at, created_by
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(id) DO UPDATE SET
                        name = excluded.name,
                        email = excluded.email,
                        phone = excluded.phone,
                        role = excluded.role,
                        is_primary = excluded.is_primary,
                        updated_at = excluded.updated_at,
                        deleted_at = NULL
                    "#,
                )
                .bind(&ct.id)
                .bind(&ct.tenant_id)
                .bind(&ct.venue_id)
                .bind(&ct.name)
                .bind(&ct.email)
                .bind(&ct.phone)
                .bind(&ct.role)
                .bind(if ct.is_primary { 1 } else { 0 })
                .bind(&ct.created_at)
                .bind(&ct.updated_at)
                .bind(&ct.deleted_at)
                .bind(&ct.created_by),
            )
            .await?;
        }

        Ok(())
    }

    async fn set_active(
        &self,
        tenant_id: &str,
        id: &str,
        active: bool,
        updated_at: &str,
    ) -> Result<()> {
        self.execute(
            sqlx::query(
                "UPDATE venue SET active = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
            )
            .bind(if active { 1 } else { 0 })
            .bind(updated_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;
        Ok(())
    }

    async fn soft_delete(&self, tenant_id: &str, id: &str, deleted_at: &str) -> Result<()> {
        self.execute(
            sqlx::query(
                "UPDATE venue SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND id = ? AND deleted_at IS NULL",
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;
        self.execute(
            sqlx::query(
                "UPDATE venue_space SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL",
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;
        self.execute(
            sqlx::query(
                "UPDATE venue_contact SET deleted_at = ?, updated_at = ? WHERE tenant_id = ? AND venue_id = ? AND deleted_at IS NULL",
            )
            .bind(deleted_at)
            .bind(deleted_at)
            .bind(tenant_id)
            .bind(id),
        )
        .await?;
        Ok(())
    }

    async fn count_active(&self, tenant_id: &str) -> Result<u64> {
        let row = self
            .fetch_one(
                sqlx::query(
                    "SELECT COUNT(*) as count FROM venue WHERE tenant_id = ? AND deleted_at IS NULL",
                )
                .bind(tenant_id),
            )
            .await?;
        let count: i64 = row.get("count");
        Ok(count as u64)
    }
}

#[async_trait]
impl TenantSettingStore for SqliteStore {
    async fn get_many(&self, tenant_id: &str, keys: &[&str]) -> Result<Vec<TenantSetting>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; keys.len()].join(", ");
        let sql = format!(
            "SELECT id, tenant_id, setting_key, setting_value, updated_at, updated_by \
             FROM tenant_setting WHERE tenant_id = ? AND setting_key IN ({placeholders})"
        );
        let mut q = sqlx::query(&sql).bind(tenant_id);
        for key in keys {
            q = q.bind(*key);
        }
        let rows = self.fetch_all(q).await?;
        Ok(rows
            .into_iter()
            .map(|r| TenantSetting {
                id: r.get("id"),
                tenant_id: r.get("tenant_id"),
                setting_key: r.get("setting_key"),
                setting_value: r.get("setting_value"),
                updated_at: r.get("updated_at"),
                updated_by: r.get("updated_by"),
            })
            .collect())
    }

    async fn upsert(&self, setting: &TenantSetting) -> Result<()> {
        self.execute(
            sqlx::query(
                r#"
                INSERT INTO tenant_setting (id, tenant_id, setting_key, setting_value, updated_at, updated_by)
                VALUES (?, ?, ?, ?, ?, ?)
                ON CONFLICT(tenant_id, setting_key) DO UPDATE SET
                    setting_value = excluded.setting_value,
                    updated_at = excluded.updated_at,
                    updated_by = excluded.updated_by
                "#,
            )
            .bind(&setting.id)
            .bind(&setting.tenant_id)
            .bind(&setting.setting_key)
            .bind(&setting.setting_value)
            .bind(&setting.updated_at)
            .bind(&setting.updated_by),
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventrent_core::domain::{
        CreateUserInput, InitialSetupInput, LoginInput, LoginPolicy, OperationMode, PersonType,
        RecoverPasswordInput,
    };
    use eventrent_core::services::{ensure_default_tenant, CoreServices};
    use eventrent_core::testing::{
        contract_audit_log, contract_authenticated_recovery_key_regeneration,
        contract_default_seeds, contract_initial_setup_and_recovery_key,
        contract_last_owner_protection, contract_password_reset_clears_lockout,
        contract_recovery_key_rotation_and_lockout, contract_system_roles,
        contract_unique_partial_indexes, contract_user_creation_and_rbac, contract_user_lockout,
        run_store_contract_suite,
    };
    use std::sync::atomic::{AtomicBool, Ordering};

    async fn create_isolated_store() -> StoreBundle {
        let pool = init_memory_db()
            .await
            .expect("Falha ao criar banco SQLite em memória isolado");
        SqliteStore::new(pool).into_bundle()
    }

    #[tokio::test]
    async fn test_contract_default_seeds() {
        let store = create_isolated_store().await;
        contract_default_seeds(&store).await;
    }

    #[tokio::test]
    async fn test_contract_system_roles() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
    }

    #[tokio::test]
    async fn test_contract_initial_setup_and_recovery_key() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        contract_initial_setup_and_recovery_key(&store, &tenant_id).await;
    }

    #[tokio::test]
    async fn test_contract_last_owner_protection() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        let (setup, services) = contract_initial_setup_and_recovery_key(&store, &tenant_id).await;
        contract_last_owner_protection(&services, &setup.session, &tenant_id).await;
    }

    #[tokio::test]
    async fn test_contract_user_creation_and_rbac() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        let (setup, services) = contract_initial_setup_and_recovery_key(&store, &tenant_id).await;
        contract_user_creation_and_rbac(&services, &setup.session, &tenant_id).await;
    }

    #[tokio::test]
    async fn test_contract_user_lockout() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        let (setup, services) = contract_initial_setup_and_recovery_key(&store, &tenant_id).await;
        let (_user, _session) =
            contract_user_creation_and_rbac(&services, &setup.session, &tenant_id).await;
        contract_user_lockout(&services, &tenant_id).await;
    }

    #[tokio::test]
    async fn test_contract_password_reset_clears_lockout() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        let (setup, services) = contract_initial_setup_and_recovery_key(&store, &tenant_id).await;
        let (user, _session) =
            contract_user_creation_and_rbac(&services, &setup.session, &tenant_id).await;
        contract_user_lockout(&services, &tenant_id).await;
        contract_password_reset_clears_lockout(&services, &setup.session, &tenant_id, &user.id)
            .await;
    }

    #[tokio::test]
    async fn test_contract_recovery_key_rotation_and_lockout() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        let (setup, services) = contract_initial_setup_and_recovery_key(&store, &tenant_id).await;
        contract_recovery_key_rotation_and_lockout(&services, &tenant_id, &setup.recovery_key)
            .await;

        // S1.3: Testa regeneração autenticada com sessão ativa
        let session = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: "ana@luzesom.com.br".to_string(),
                    password: "AnaRecuperada#2026".to_string(),
                },
                &LoginPolicy::default(),
                30,
            )
            .await
            .expect("Login do proprietário após recuperação deve funcionar");

        let regenerated_key = contract_authenticated_recovery_key_regeneration(
            &services,
            &session,
            "AnaRecuperada#2026",
        )
        .await;

        // A nova chave regenerada permite recuperar a senha novamente
        let second_recovery = services
            .recover_password(
                &tenant_id,
                &RecoverPasswordInput {
                    email: "ana@luzesom.com.br".to_string(),
                    recovery_key: regenerated_key,
                    new_password: "AnaNovaSenha#2026".to_string(),
                },
                &LoginPolicy::default(),
            )
            .await;
        assert!(second_recovery.is_ok());
    }

    #[tokio::test]
    async fn test_contract_audit_log() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        let (setup, services) = contract_initial_setup_and_recovery_key(&store, &tenant_id).await;
        let (user, _session) =
            contract_user_creation_and_rbac(&services, &setup.session, &tenant_id).await;
        contract_user_lockout(&services, &tenant_id).await;
        contract_password_reset_clears_lockout(&services, &setup.session, &tenant_id, &user.id)
            .await;
        contract_recovery_key_rotation_and_lockout(&services, &tenant_id, &setup.recovery_key)
            .await;
        contract_audit_log(&store, &tenant_id).await;
    }

    #[tokio::test]
    async fn test_audit_log_triggers_abort_update_and_delete() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao criar banco SQLite em memória");
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = contract_default_seeds(&store).await;

        let entry = AuditLogEntry {
            id: Uuid::now_v7().to_string(),
            tenant_id: tenant_id.clone(),
            actor_user_id: None,
            action: "test.event".to_string(),
            entity_type: "test".to_string(),
            entity_id: "123".to_string(),
            summary: "Registro original imutável".to_string(),
            created_at: Utc::now().to_rfc3339(),
            created_by: None,
        };
        store
            .audit
            .append(&entry)
            .await
            .expect("Falha ao inserir auditoria");

        // 1. Tentar fazer UPDATE direto via SQL deve falhar pelo trigger
        let update_res = sqlx::query("UPDATE audit_log SET summary = 'adulterado' WHERE id = ?")
            .bind(&entry.id)
            .execute(&pool)
            .await;
        assert!(
            update_res.is_err(),
            "Trigger de UPDATE em audit_log deve abortar a transação"
        );
        let update_err = update_res.unwrap_err().to_string();
        assert!(
            update_err.contains("audit_log é append-only: UPDATE não permitido"),
            "Erro inesperado no trigger de UPDATE: {update_err}"
        );

        // 2. Tentar fazer DELETE direto via SQL deve falhar pelo trigger
        let delete_res = sqlx::query("DELETE FROM audit_log WHERE id = ?")
            .bind(&entry.id)
            .execute(&pool)
            .await;
        assert!(
            delete_res.is_err(),
            "Trigger de DELETE em audit_log deve abortar a transação"
        );
        let delete_err = delete_res.unwrap_err().to_string();
        assert!(
            delete_err.contains("audit_log é append-only: DELETE não permitido"),
            "Erro inesperado no trigger de DELETE: {delete_err}"
        );
    }

    #[tokio::test]
    async fn test_contract_unique_partial_indexes() {
        let store = create_isolated_store().await;
        let tenant_id = contract_default_seeds(&store).await;
        contract_system_roles(&store, &tenant_id).await;
        contract_unique_partial_indexes(&store, &tenant_id).await;
    }

    #[tokio::test]
    async fn test_sqlite_store_contract_suite() {
        run_store_contract_suite(|| async {
            let pool = init_memory_db()
                .await
                .expect("Falha ao criar banco SQLite em memória");
            SqliteStore::new(pool).into_bundle()
        })
        .await;
    }

    #[tokio::test]
    async fn test_init_db_with_spaces_and_accents_in_path() {
        let temp_base = std::env::temp_dir().join(format!(
            "eventrent_test_{}_João Silva & Locação São Paulo",
            Uuid::now_v7()
        ));
        std::fs::create_dir_all(&temp_base).expect("Falha ao criar pasta temporária com acentos");

        let db_path = temp_base.join("dados de locação áudio & vídeo.db");

        let pool = init_db(&db_path)
            .await
            .expect("Falha ao inicializar banco em caminho com espaços e acentos");
        let store = SqliteStore::new(pool.clone()).into_bundle();

        let tenant_id_first =
            ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
                .await
                .expect("Falha ao garantir tenant padrão");
        let tenant_id_second =
            ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
                .await
                .expect("Segunda chamada idempotente a ensure_default_tenant falhou");

        assert_eq!(tenant_id_first, tenant_id_second);
        assert!(Uuid::parse_str(&tenant_id_first).is_ok());

        let branding = store
            .branding
            .get_by_tenant_id(&tenant_id_first)
            .await
            .expect("Falha ao ler branding no caminho com acentos")
            .expect("Branding padrão deve existir após ensure_default_tenant");

        assert_eq!(branding.company_name, "Minha empresa");
        assert!(db_path.exists());

        pool.close().await;
        let _ = std::fs::remove_dir_all(&temp_base);
    }

    struct FailingAuditStore {
        inner: Arc<dyn AuditStore>,
        should_fail: Arc<AtomicBool>,
    }

    #[async_trait]
    impl AuditStore for FailingAuditStore {
        async fn append(&self, entry: &AuditLogEntry) -> Result<()> {
            if self.should_fail.load(Ordering::SeqCst) {
                return Err(CoreError::Internal(
                    "Falha injetada no append de auditoria para teste de rollback".to_string(),
                ));
            }
            self.inner.append(entry).await
        }

        async fn list_by_tenant(
            &self,
            tenant_id: &str,
            limit: usize,
        ) -> Result<Vec<AuditLogEntry>> {
            self.inner.list_by_tenant(tenant_id, limit).await
        }
    }

    struct FailingTxManager {
        pool: DbPool,
        should_fail_audit: Arc<AtomicBool>,
    }

    #[async_trait]
    impl TransactionManager for FailingTxManager {
        async fn begin_transaction(&self) -> Result<Box<dyn TxStoreBundle>> {
            let tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(map_sqlx_err)?;
            let tx_mutex = Arc::new(tokio::sync::Mutex::new(Some(tx)));
            let store = Arc::new(SqliteStore {
                executor: SqliteExecutor::Tx(tx_mutex.clone()),
            });
            let failing_audit = Arc::new(FailingAuditStore {
                inner: store.clone(),
                should_fail: self.should_fail_audit.clone(),
            });

            Ok(Box::new(SqliteTxStoreBundle {
                tx: tx_mutex,
                tenants: store.clone(),
                branding: store.clone(),
                roles: store.clone(),
                users: store.clone(),
                audit: failing_audit,
                customers: store.clone(),
                venues: store.clone(),
                settings: store.clone(),
                catalog: store.clone(),
                inventory: store,
            }))
        }
    }

    #[tokio::test]
    async fn test_c1_transaction_rollback_guarantee() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao inicializar banco em memória");
        let should_fail_audit = Arc::new(AtomicBool::new(false));
        let tx_manager = Arc::new(FailingTxManager {
            pool: pool.clone(),
            should_fail_audit: should_fail_audit.clone(),
        });
        let normal_store = SqliteStore::new(pool.clone());
        let bundle = StoreBundle {
            tenants: Arc::new(normal_store.clone()),
            branding: Arc::new(normal_store.clone()),
            roles: Arc::new(normal_store.clone()),
            users: Arc::new(normal_store.clone()),
            audit: Arc::new(normal_store.clone()),
            customers: Arc::new(normal_store.clone()),
            venues: Arc::new(normal_store.clone()),
            settings: Arc::new(normal_store.clone()),
            catalog: Arc::new(normal_store.clone()),
            inventory: Arc::new(normal_store),
            tx_manager: Some(tx_manager),
        };
        let services = CoreServices::new(bundle.clone());
        let tenant_id = ensure_default_tenant(bundle.tenants.as_ref(), bundle.branding.as_ref())
            .await
            .expect("Falha ao criar tenant padrão");

        // 1. Falha injetada no complete_initial_setup
        should_fail_audit.store(true, Ordering::SeqCst);
        let setup_input = InitialSetupInput {
            mode: OperationMode::Local,
            company_name: "Empresa Rollback LTDA".to_string(),
            owner_name: "Dono Teste".to_string(),
            owner_email: "dono.rollback@empresa.com".to_string(),
            owner_password: "SenhaSegura#2026".to_string(),
        };
        let setup_err = services
            .complete_initial_setup(&tenant_id, &setup_input, 30)
            .await;
        assert!(
            setup_err.is_err(),
            "Setup inicial deve falhar com erro injetado"
        );

        // Prova que NADA foi gravado:
        let users_count = bundle.users.count_by_tenant(&tenant_id).await.unwrap();
        assert_eq!(
            users_count, 0,
            "Nenhum usuário deve ter sido gravado após rollback"
        );

        let branding = bundle
            .branding
            .get_by_tenant_id(&tenant_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            branding.company_name, "Minha empresa",
            "Nome da empresa não deve ter sido alterado"
        );

        let audits = bundle.audit.list_by_tenant(&tenant_id, 10).await.unwrap();
        assert_eq!(
            audits.len(),
            0,
            "Nenhum registro de auditoria deve existir após rollback"
        );

        // 2. Agora permite o setup inicial ser concluído com sucesso
        should_fail_audit.store(false, Ordering::SeqCst);
        let setup_ok = services
            .complete_initial_setup(&tenant_id, &setup_input, 30)
            .await
            .expect("Setup deve suceder com auditoria habilitada");
        let session = setup_ok.session;

        // 3. Falha injetada no create_user
        should_fail_audit.store(true, Ordering::SeqCst);
        let roles = bundle.roles.list_by_tenant(&tenant_id).await.unwrap();
        let comm_role = roles.iter().find(|r| r.slug == "commercial").unwrap();

        let create_err = services
            .create_user(
                &session,
                &CreateUserInput {
                    name: "Vendedor Rollback".to_string(),
                    email: "vendedor.rollback@empresa.com".to_string(),
                    password: "SenhaVendedor#2026".to_string(),
                    role_id: comm_role.id.clone(),
                },
            )
            .await;
        assert!(
            create_err.is_err(),
            "create_user deve falhar com erro injetado"
        );

        // Prova que NADA foi gravado no create_user:
        let created_user = bundle
            .users
            .find_by_email(&tenant_id, "vendedor.rollback@empresa.com")
            .await
            .unwrap();
        assert!(
            created_user.is_none(),
            "Usuário NÃO deve existir no banco após rollback"
        );

        let audits_after_create_fail = bundle.audit.list_by_tenant(&tenant_id, 20).await.unwrap();
        assert!(
            !audits_after_create_fail
                .iter()
                .any(|a| a.action == "user.created" && a.summary.contains("Vendedor Rollback")),
            "Auditoria de user.created NÃO deve existir após rollback"
        );

        // 4. Falha injetada no recover_password
        let original_password = "SenhaSegura#2026";
        let new_password = "NovaSenhaTentada#2026";
        should_fail_audit.store(true, Ordering::SeqCst);

        let recover_err = services
            .recover_password(
                &tenant_id,
                &RecoverPasswordInput {
                    email: session.email.clone(),
                    recovery_key: setup_ok.recovery_key.clone(),
                    new_password: new_password.to_string(),
                },
                &LoginPolicy::default(),
            )
            .await;
        assert!(
            recover_err.is_err(),
            "recover_password deve falhar com erro injetado"
        );

        // Desativa a falha injetada para permitir verificar as credenciais normalmente
        should_fail_audit.store(false, Ordering::SeqCst);

        // Prova que NADA foi gravado no recover_password:
        let login_with_new = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: session.email.clone(),
                    password: new_password.to_string(),
                },
                &LoginPolicy::default(),
                30,
            )
            .await;
        assert!(matches!(login_with_new, Err(CoreError::InvalidCredentials)));

        // Login com a senha original ainda funciona
        let login_with_original = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: session.email.clone(),
                    password: original_password.to_string(),
                },
                &LoginPolicy::default(),
                30,
            )
            .await;
        assert!(
            login_with_original.is_ok(),
            "Senha original deve continuar intacta após rollback"
        );

        let audits_after_recover_fail = bundle.audit.list_by_tenant(&tenant_id, 50).await.unwrap();
        assert!(
            !audits_after_recover_fail
                .iter()
                .any(|a| a.action == "user.password_recovered"),
            "Auditoria de password_recovered NÃO deve existir após rollback"
        );
    }

    #[tokio::test]
    async fn test_c2_login_failure_persists_counter_and_lockout_despite_returning_err() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao inicializar banco em memória");
        let store = SqliteStore::new(pool).into_bundle();
        let services = CoreServices::new(store.clone());
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();

        let setup = services
            .complete_initial_setup(
                &tenant_id,
                &InitialSetupInput {
                    mode: OperationMode::Local,
                    company_name: "Empresa Login Test".to_string(),
                    owner_name: "Dono".to_string(),
                    owner_email: "dono.login@empresa.com".to_string(),
                    owner_password: "SenhaCerta#2026".to_string(),
                },
                30,
            )
            .await
            .unwrap();

        let policy = LoginPolicy {
            reveal_account_locked: true,
        };

        // Tentativa 1 com senha incorreta
        let err1 = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: setup.session.email.clone(),
                    password: "SenhaIncorreta#1".to_string(),
                },
                &policy,
                30,
            )
            .await;
        assert!(matches!(err1, Err(CoreError::InvalidCredentials)));

        // Prova que failed_attempts foi gravado (1) e auditoria gerada
        let user = store
            .users
            .find_by_email(&tenant_id, &setup.session.email)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.failed_attempts, 1);
        assert!(user.locked_until.is_none());
        let audits = store.audit.list_by_tenant(&tenant_id, 10).await.unwrap();
        assert!(audits.iter().any(|a| a.action == "auth.login_failed"));

        // Tentativas 2, 3 e 4
        for i in 2..=4 {
            let res = services
                .login(
                    &tenant_id,
                    &LoginInput {
                        email: setup.session.email.clone(),
                        password: format!("SenhaIncorreta#{i}"),
                    },
                    &policy,
                    30,
                )
                .await;
            assert!(matches!(res, Err(CoreError::InvalidCredentials)));
            let user = store
                .users
                .find_by_email(&tenant_id, &setup.session.email)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(user.failed_attempts, i);
            assert!(user.locked_until.is_none());
        }

        // Tentativa 5: atinge o limite e bloqueia a conta
        let err5 = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: setup.session.email.clone(),
                    password: "SenhaIncorreta#5".to_string(),
                },
                &policy,
                30,
            )
            .await;
        assert!(matches!(err5, Err(CoreError::AccountLocked { .. })));

        let user_locked = store
            .users
            .find_by_email(&tenant_id, &setup.session.email)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user_locked.failed_attempts, 5);
        assert!(
            user_locked.locked_until.is_some(),
            "locked_until deve estar preenchido"
        );

        let audits_locked = store.audit.list_by_tenant(&tenant_id, 20).await.unwrap();
        assert!(audits_locked
            .iter()
            .any(|a| a.action == "auth.account_locked"));
    }

    #[tokio::test]
    async fn test_recovery_failure_persists_counter_and_lockout_despite_returning_err() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao inicializar banco em memória");
        let store = SqliteStore::new(pool).into_bundle();
        let services = CoreServices::new(store.clone());
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();

        let setup = services
            .complete_initial_setup(
                &tenant_id,
                &InitialSetupInput {
                    mode: OperationMode::Local,
                    company_name: "Empresa Recovery Test".to_string(),
                    owner_name: "Dono".to_string(),
                    owner_email: "dono.recovery@empresa.com".to_string(),
                    owner_password: "SenhaCerta#2026".to_string(),
                },
                30,
            )
            .await
            .unwrap();

        let policy = LoginPolicy {
            reveal_account_locked: true,
        };

        // Tentativa 1 com chave de recuperação inválida
        let err1 = services
            .recover_password(
                &tenant_id,
                &RecoverPasswordInput {
                    email: setup.session.email.clone(),
                    recovery_key: "ER-CHAVE-INVALIDA-0001".to_string(),
                    new_password: "NovaSenha#2026".to_string(),
                },
                &policy,
            )
            .await;
        assert!(matches!(err1, Err(CoreError::InvalidCredentials)));

        // Prova que recovery_failed_attempts foi gravado (1) e auditoria de falha gerada
        let user = store
            .users
            .find_by_email(&tenant_id, &setup.session.email)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.recovery_failed_attempts, 1);
        assert!(user.recovery_locked_until.is_none());
        let audits = store.audit.list_by_tenant(&tenant_id, 10).await.unwrap();
        assert!(audits.iter().any(|a| a.action == "auth.recovery_failed"));

        // Tentativas 2, 3 e 4
        for i in 2..=4 {
            let res = services
                .recover_password(
                    &tenant_id,
                    &RecoverPasswordInput {
                        email: setup.session.email.clone(),
                        recovery_key: format!("ER-CHAVE-INVALIDA-000{i}"),
                        new_password: "NovaSenha#2026".to_string(),
                    },
                    &policy,
                )
                .await;
            assert!(matches!(res, Err(CoreError::InvalidCredentials)));
            let user = store
                .users
                .find_by_email(&tenant_id, &setup.session.email)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(user.recovery_failed_attempts, i);
            assert!(user.recovery_locked_until.is_none());
        }

        // Tentativa 5: atinge o limite e bloqueia a recuperação
        let err5 = services
            .recover_password(
                &tenant_id,
                &RecoverPasswordInput {
                    email: setup.session.email.clone(),
                    recovery_key: "ER-CHAVE-INVALIDA-0005".to_string(),
                    new_password: "NovaSenha#2026".to_string(),
                },
                &policy,
            )
            .await;
        assert!(matches!(err5, Err(CoreError::AccountLocked { .. })));

        let user_locked = store
            .users
            .find_by_email(&tenant_id, &setup.session.email)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user_locked.recovery_failed_attempts, 5);
        assert!(
            user_locked.recovery_locked_until.is_some(),
            "recovery_locked_until deve estar preenchido no banco"
        );

        let audits_locked = store.audit.list_by_tenant(&tenant_id, 20).await.unwrap();
        assert!(audits_locked
            .iter()
            .any(|a| a.action == "auth.recovery_locked"));

        // Prova proteção anti-enumeração: com reveal_account_locked = false, retorna InvalidCredentials
        let policy_masked = LoginPolicy {
            reveal_account_locked: false,
        };
        let err_masked = services
            .recover_password(
                &tenant_id,
                &RecoverPasswordInput {
                    email: setup.session.email.clone(),
                    recovery_key: "ER-CHAVE-QUALQUER-0000".to_string(),
                    new_password: "NovaSenha#2026".to_string(),
                },
                &policy_masked,
            )
            .await;
        assert!(matches!(err_masked, Err(CoreError::InvalidCredentials)));

        // Prova proteção anti-enumeração com e-mail inexistente: retorna InvalidCredentials
        let err_non_existent = services
            .recover_password(
                &tenant_id,
                &RecoverPasswordInput {
                    email: "naoexiste@luzesom.com.br".to_string(),
                    recovery_key: "ER-CHAVE-QUALQUER-0000".to_string(),
                    new_password: "NovaSenha#2026".to_string(),
                },
                &LoginPolicy::default(),
            )
            .await;
        assert!(matches!(
            err_non_existent,
            Err(CoreError::InvalidCredentials)
        ));
    }

    #[tokio::test]
    async fn test_c3_concurrency_with_multiple_connections_on_temp_file() {
        let temp_dir =
            std::env::temp_dir().join(format!("eventrent_concurrency_{}", Uuid::now_v7()));
        std::fs::create_dir_all(&temp_dir).expect("Falha ao criar pasta temporária");
        let db_path = temp_dir.join("concurrency_test.db");

        let pool = init_db(&db_path)
            .await
            .expect("Falha ao inicializar banco em arquivo com múltiplas conexões");
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let services = Arc::new(CoreServices::new(store.clone()));

        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();

        let setup = services
            .complete_initial_setup(
                &tenant_id,
                &InitialSetupInput {
                    mode: OperationMode::Local,
                    company_name: "Locadora Concorrente".to_string(),
                    owner_name: "Proprietário".to_string(),
                    owner_email: "dono@concorrencia.com".to_string(),
                    owner_password: "SenhaForte#2026".to_string(),
                },
                30,
            )
            .await
            .unwrap();

        let num_tasks = 10;
        let mut handles = Vec::with_capacity(num_tasks);

        for i in 0..num_tasks {
            let services = services.clone();
            let tenant_id = tenant_id.clone();
            let email = setup.session.email.clone();
            let wrong_pw = format!("SenhaErradaConcorrente#{i}");

            handles.push(tokio::spawn(async move {
                services
                    .login(
                        &tenant_id,
                        &LoginInput {
                            email,
                            password: wrong_pw,
                        },
                        &LoginPolicy {
                            reveal_account_locked: false,
                        },
                        30,
                    )
                    .await
            }));
        }

        for handle in handles {
            let res = handle.await.expect("Task tokio em pânico");
            assert!(
                matches!(res, Err(CoreError::InvalidCredentials)),
                "Todas as tarefas concorrentes devem retornar InvalidCredentials sem erro de lock/busy: {:?}",
                res
            );
        }

        let user = store
            .users
            .find_by_email(&tenant_id, &setup.session.email)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            user.failed_attempts, 10,
            "Contagem exata de 10 tentativas falhas esperada sem perda por concorrência"
        );
        assert!(
            user.locked_until.is_some(),
            "Usuário deve ter sido bloqueado"
        );

        let audits = store.audit.list_by_tenant(&tenant_id, 50).await.unwrap();
        let failure_audits: Vec<_> = audits
            .iter()
            .filter(|a| a.action == "auth.login_failed" || a.action == "auth.account_locked")
            .collect();
        assert_eq!(
            failure_audits.len(),
            10,
            "Auditoria deve conter exatamente 10 registros de falha/bloqueio persistidos"
        );

        pool.close().await;
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_c5_contract_suite_running_inside_transaction() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao criar banco SQLite em memória");

        let tx = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .expect("Falha ao iniciar BEGIN IMMEDIATE");
        let tx_mutex = Arc::new(tokio::sync::Mutex::new(Some(tx)));
        let store = Arc::new(SqliteStore {
            executor: SqliteExecutor::Tx(tx_mutex.clone()),
        });

        let bundle = StoreBundle {
            tenants: store.clone(),
            branding: store.clone(),
            roles: store.clone(),
            users: store.clone(),
            audit: store.clone(),
            customers: store.clone(),
            venues: store.clone(),
            settings: store.clone(),
            catalog: store.clone(),
            inventory: store.clone(),
            tx_manager: None,
        };

        let tenant_id = contract_default_seeds(&bundle).await;
        contract_system_roles(&bundle, &tenant_id).await;

        let (setup_result, services) =
            contract_initial_setup_and_recovery_key(&bundle, &tenant_id).await;

        contract_last_owner_protection(&services, &setup_result.session, &tenant_id).await;

        let (commercial_user, _commercial_session) =
            contract_user_creation_and_rbac(&services, &setup_result.session, &tenant_id).await;

        contract_user_lockout(&services, &tenant_id).await;

        contract_password_reset_clears_lockout(
            &services,
            &setup_result.session,
            &tenant_id,
            &commercial_user.id,
        )
        .await;

        contract_recovery_key_rotation_and_lockout(
            &services,
            &tenant_id,
            &setup_result.recovery_key,
        )
        .await;

        contract_audit_log(&bundle, &tenant_id).await;

        contract_unique_partial_indexes(&bundle, &tenant_id).await;

        let mut guard = tx_mutex.lock().await;
        let tx_handle = guard.take().expect("Transação deve estar aberta");
        tx_handle
            .commit()
            .await
            .expect("Falha ao comitar transação da suíte de contrato");
    }

    #[test]
    fn test_map_sqlx_err_transient_and_permanent_classification() {
        use std::borrow::Cow;

        #[derive(Debug)]
        struct MockDbError {
            code: Option<String>,
            message: String,
        }

        impl std::fmt::Display for MockDbError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.message)
            }
        }

        impl std::error::Error for MockDbError {}

        impl sqlx::error::DatabaseError for MockDbError {
            fn message(&self) -> &str {
                &self.message
            }
            fn code(&self) -> Option<Cow<'_, str>> {
                self.code.as_deref().map(Cow::Borrowed)
            }
            fn kind(&self) -> sqlx::error::ErrorKind {
                sqlx::error::ErrorKind::Other
            }
            fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
                self
            }
            fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
                self
            }
            fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
                self
            }
        }

        fn make_db_err(code: Option<&str>, msg: &str) -> sqlx::Error {
            sqlx::Error::Database(Box::new(MockDbError {
                code: code.map(String::from),
                message: msg.to_string(),
            }))
        }

        // 1. Códigos SQLite de conflito transitório
        let transient_codes = [
            ("5", "database is locked / busy"),
            ("6", "database table is locked"),
            ("261", "database busy: recovery in progress"),
            ("517", "database busy: snapshot conflict"),
            ("773", "database busy: timeout expired"),
            ("262", "table locked: shared cache"),
            ("518", "virtual table locked"),
        ];

        for (code, msg) in transient_codes {
            let err = make_db_err(Some(code), msg);
            let mapped = map_sqlx_err(err);
            assert!(
                matches!(mapped, CoreError::TransientConflict(_)),
                "Código {code} ({msg}) deveria virar CoreError::TransientConflict, mas virou: {mapped:?}"
            );
        }

        // 2. Erros de unicidade e integridade referencial com códigos mapeados
        let unique_err = make_db_err(
            Some("2067"),
            "UNIQUE constraint failed: customer.document_number",
        );
        assert_eq!(
            map_sqlx_err(unique_err),
            CoreError::Conflict("Registro conflitante já existe.".to_string())
        );

        let pk_err = make_db_err(Some("1555"), "PRIMARY KEY constraint failed: customer.id");
        assert_eq!(
            map_sqlx_err(pk_err),
            CoreError::Conflict("Registro conflitante já existe.".to_string())
        );

        let fk_err = make_db_err(Some("787"), "FOREIGN KEY constraint failed");
        assert_eq!(
            map_sqlx_err(fk_err),
            CoreError::Validation("Registro relacionado não encontrado ou inválido.".to_string())
        );

        // 3. PoolTimedOut
        let pool_timeout = sqlx::Error::PoolTimedOut;
        assert!(matches!(
            map_sqlx_err(pool_timeout),
            CoreError::TransientConflict(_)
        ));

        // 4. Sem código ou fallback contains("busy") removido:
        // Mensagem de texto "busy" sem código numérico NÃO vira TransientConflict,
        // e nunca vaza texto cru SQL para o usuário.
        let msg_busy = make_db_err(None, "operational error: database is busy");
        assert_eq!(
            map_sqlx_err(msg_busy),
            CoreError::Database("Erro interno de banco de dados. Operação cancelada.".to_string())
        );

        let msg_locked = make_db_err(None, "locking protocol error: table locked");
        assert_eq!(
            map_sqlx_err(msg_locked),
            CoreError::Database("Erro interno de banco de dados. Operação cancelada.".to_string())
        );

        // 5. Códigos permanentes retornam mensagem genérica segura, nunca SQL cru
        let permanent_codes = [
            ("1", "syntax error in SQL statement"),
            ("14", "unable to open database file"),
            ("8", "attempt to write a readonly database"),
        ];

        for (code, msg) in permanent_codes {
            let err = make_db_err(Some(code), msg);
            let mapped = map_sqlx_err(err);
            assert_eq!(
                mapped,
                CoreError::Database("Erro interno de banco de dados. Operação cancelada.".to_string()),
                "Código permanente {code} ({msg}) deveria virar CoreError::Database genérico, mas virou: {mapped:?}"
            );
        }

        // 6. Outros tipos de sqlx::Error que não são de banco
        let row_not_found = sqlx::Error::RowNotFound;
        assert_eq!(
            map_sqlx_err(row_not_found),
            CoreError::Database("Erro interno de banco de dados. Operação cancelada.".to_string())
        );
    }

    #[tokio::test]
    async fn test_save_branding_audit_log_transactional_and_never_logs_image_data() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao criar banco SQLite em memória");
        let store = SqliteStore::new(pool).into_bundle();
        let services = CoreServices::new(store.clone());
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();

        let setup = services
            .complete_initial_setup(
                &tenant_id,
                &InitialSetupInput {
                    mode: OperationMode::Local,
                    company_name: "Locadora Audit Test".to_string(),
                    owner_name: "Ana Dono".to_string(),
                    owner_email: "ana.audit@empresa.com".to_string(),
                    owner_password: "SenhaSegura#2026".to_string(),
                },
                30,
            )
            .await
            .unwrap();

        let png_data = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY44YAAAAASUVORK5CYII=";
        let update_input = UpdateBrandingInput {
            company_name: "Locadora Visual Novo".to_string(),
            primary_color: "#1e40af".to_string(),
            secondary_color: "#3b82f6".to_string(),
            accent_color: "#f59e0b".to_string(),
            logo_url: Some(png_data.to_string()),
            logo_dark_url: Some(png_data.to_string()),
            icon_url: Some(png_data.to_string()),
        };

        let updated = services
            .save_branding(&setup.session, &update_input)
            .await
            .expect("save_branding deve ser bem-sucedido");

        assert_eq!(updated.company_name, "Locadora Visual Novo");

        // Consulta a auditoria e comprova que NUNCA há dados binários ou Data URI gravados
        let audits = store.audit.list_by_tenant(&tenant_id, 20).await.unwrap();
        let branding_audit = audits
            .iter()
            .find(|a| a.action == "branding.updated")
            .expect("Registro de auditoria branding.updated deve existir");

        assert_eq!(branding_audit.entity_type, "tenant_branding");
        assert_eq!(branding_audit.entity_id, updated.id);
        assert_eq!(
            branding_audit.actor_user_id.as_deref(),
            Some(setup.session.user_id.as_str())
        );

        // Prova estrita: o sumário é conciso, informativo e sem payload binário
        assert!(branding_audit
            .summary
            .contains("Identidade visual atualizada para 'Locadora Visual Novo'"));
        assert!(branding_audit.summary.contains("logo_claro: true"));
        assert!(branding_audit.summary.contains("logo_escuro: true"));
        assert!(branding_audit.summary.contains("icone: true"));
        assert!(!branding_audit.summary.contains("data:image"));
        assert!(!branding_audit.summary.contains("base64"));
        assert!(!branding_audit.summary.contains("iVBORw0KGgo"));
        assert!(branding_audit.summary.len() < 300);
    }

    #[tokio::test]
    async fn test_benchmark_20k_customers_search_and_pagination() {
        use std::time::Instant;

        let pool = init_memory_db()
            .await
            .expect("Falha ao criar banco SQLite em memória");
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();

        let insert_start = Instant::now();
        let mut tx = pool.begin().await.expect("Falha ao abrir transação");
        let now = "2026-11-11T12:00:00Z";

        for i in 0..20_000usize {
            let id = format!("cust-bench-{i:05}");
            let person_type = if i % 3 == 0 { "individual" } else { "legal" };
            let name = format!("Empresa Evento Audiovisual {i:05}");
            let trade_name = format!("Evento {i:05}");
            let doc = format!("{:014}", 10_000_000_000_000u64 + i as u64);
            let search_text = format!(
                "empresa evento audiovisual {i:05} evento {i:05} {doc} contato{i}@eventos.com.br"
            );
            let name_sort = format!("empresa evento audiovisual {i:05}");

            sqlx::query(
                r#"
                INSERT INTO customer (
                    id, tenant_id, person_type, name, trade_name, document_type,
                    document_number, state_registration, municipal_registration, notes,
                    active, search_text, name_sort, created_at, updated_at, deleted_at, created_by
                ) VALUES (?, ?, ?, ?, ?, 'cnpj', ?, NULL, NULL, NULL, 1, ?, ?, ?, ?, NULL, NULL)
                "#,
            )
            .bind(&id)
            .bind(&tenant_id)
            .bind(person_type)
            .bind(&name)
            .bind(&trade_name)
            .bind(&doc)
            .bind(&search_text)
            .bind(&name_sort)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await
            .expect("Falha ao inserir cliente de benchmark");
        }
        tx.commit().await.expect("Falha ao comitar lote de 20k");
        let insert_ms = insert_start.elapsed().as_millis();

        // 1. Primeira página (limit 50)
        let page1_start = Instant::now();
        let page1 = store
            .customers
            .list(
                &tenant_id,
                &CustomerFilter {
                    query: None,
                    person_type: None,
                    role_filter: eventrent_core::domain::CustomerRoleFilter::All,
                    cursor: None,
                    limit: Some(50),
                },
            )
            .await
            .expect("Falha ao listar primeira página");
        let page1_ms = page1_start.elapsed().as_millis();

        assert_eq!(page1.items.len(), 50);
        assert!(page1.has_more);
        assert!(page1.next_cursor.is_some());
        assert!(
            page1_ms < 500,
            "Primeira página demorou {page1_ms}ms (limite 500ms)"
        );

        // 2. Segunda página via cursor
        let page2_start = Instant::now();
        let page2 = store
            .customers
            .list(
                &tenant_id,
                &CustomerFilter {
                    query: None,
                    person_type: None,
                    role_filter: eventrent_core::domain::CustomerRoleFilter::All,
                    cursor: page1.next_cursor.clone(),
                    limit: Some(50),
                },
            )
            .await
            .expect("Falha ao listar segunda página via cursor");
        let page2_ms = page2_start.elapsed().as_millis();

        assert_eq!(page2.items.len(), 50);
        assert_ne!(page2.items[0].id, page1.items[0].id);
        assert!(
            page2_ms < 500,
            "Segunda página por cursor demorou {page2_ms}ms (limite 500ms)"
        );

        // 3. Busca textual multi-palavra em 20.000 registros
        let search_start = Instant::now();
        let search_res = store
            .customers
            .list(
                &tenant_id,
                &CustomerFilter {
                    query: Some("empresa 15432".to_string()),
                    person_type: None,
                    role_filter: eventrent_core::domain::CustomerRoleFilter::All,
                    cursor: None,
                    limit: Some(50),
                },
            )
            .await
            .expect("Falha na busca entre 20.000 clientes");
        let search_ms = search_start.elapsed().as_millis();

        assert_eq!(search_res.items.len(), 1);
        assert_eq!(search_res.items[0].id, "cust-bench-15432");
        assert!(
            search_ms < 500,
            "Busca textual em 20k clientes demorou {search_ms}ms (limite 500ms)"
        );

        println!(
            "[BENCHMARK 20K CLIENTES] insert={insert_ms}ms, page1={page1_ms}ms, page2_cursor={page2_ms}ms, search={search_ms}ms"
        );
    }

    #[tokio::test]
    async fn test_migration_0005_rebuilds_and_preserves_existing_customer_data() {
        let db_path = std::env::temp_dir().join(format!("eventrent_mig0005_{}.db", Uuid::now_v7()));
        let db_url = format!("sqlite://{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect(&db_url)
            .await
            .expect("connect sqlite");

        sqlx::query("PRAGMA foreign_keys = ON;")
            .execute(&pool)
            .await
            .expect("fk on");

        // Aplica migrações 0001..0004 manualmente para simular banco existente antes da 0005
        for mig in [
            include_str!("../migrations/0001_init_tenant_and_branding.sql"),
            include_str!("../migrations/0002_users_roles_and_audit.sql"),
            include_str!("../migrations/0003_branding_dark_logo_and_icon.sql"),
            include_str!("../migrations/0004_customers.sql"),
        ] {
            sqlx::raw_sql(mig)
                .execute(&pool)
                .await
                .expect("apply 0001..0004");
        }

        let now = "2026-11-12T10:00:00Z";
        sqlx::query("INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at) VALUES ('t1', 't1', 'Locadora', 'locadora', ?, ?)")
            .bind(now).bind(now).execute(&pool).await.expect("insert tenant");
        sqlx::query("INSERT INTO customer (id, tenant_id, person_type, name, document_number, search_text, name_sort, created_at, updated_at) VALUES ('c1', 't1', 'individual', 'Maria Silva', '52998224725', 'maria silva', 'maria silva', ?, ?)")
            .bind(now).bind(now).execute(&pool).await.expect("insert customer");
        sqlx::query("INSERT INTO customer_contact (id, customer_id, name, email, is_primary, created_at, updated_at) VALUES ('cc1', 'c1', 'Maria', 'maria@ex.com', 1, ?, ?)")
            .bind(now).bind(now).execute(&pool).await.expect("insert contact");
        sqlx::query("INSERT INTO customer_address (id, customer_id, label, street, number, neighborhood, city, state, postal_code, is_primary, created_at, updated_at) VALUES ('ca1', 'c1', 'Sede', 'Rua A', '10', 'Centro', 'SP', 'SP', '01001000', 1, ?, ?)")
            .bind(now).bind(now).execute(&pool).await.expect("insert address");

        // Executa a 0005 preservando dados
        sqlx::raw_sql(include_str!("../migrations/0005_customers_rev.sql"))
            .execute(&pool)
            .await
            .expect("apply 0005");

        let row = sqlx::query(
            "SELECT document_type, document_number, active FROM customer WHERE id = 'c1'",
        )
        .fetch_one(&pool)
        .await
        .expect("fetch c1");
        let doc_type: String = row.get("document_type");
        let doc_num: Option<String> = row.get("document_number");
        let active: i64 = row.get("active");
        assert_eq!(doc_type, "cpf");
        assert_eq!(doc_num.as_deref(), Some("52998224725"));
        assert_eq!(active, 1);

        let crow = sqlx::query("SELECT tenant_id FROM customer_contact WHERE id = 'cc1'")
            .fetch_one(&pool)
            .await
            .expect("fetch cc1");
        let c_tenant: String = crow.get("tenant_id");
        assert_eq!(c_tenant, "t1");

        let arow = sqlx::query("SELECT tenant_id, country FROM customer_address WHERE id = 'ca1'")
            .fetch_one(&pool)
            .await
            .expect("fetch ca1");
        let a_tenant: String = arow.get("tenant_id");
        let a_country: String = arow.get("country");
        assert_eq!(a_tenant, "t1");
        assert_eq!(a_country, "BR");

        // EXPLAIN QUERY PLAN da busca por trecho (sem idx_customer_tenant_search)
        let plan_rows = sqlx::query(
            "EXPLAIN QUERY PLAN SELECT id FROM customer WHERE tenant_id = 't1' AND deleted_at IS NULL AND search_text LIKE '%maria%' ORDER BY name_sort ASC, id ASC LIMIT 51",
        )
        .fetch_all(&pool)
        .await
        .expect("explain query plan");
        for pr in &plan_rows {
            let detail: String = pr.get("detail");
            println!("[EXPLAIN QUERY PLAN] {detail}");
            assert!(!detail.contains("idx_customer_tenant_search"));
        }

        // Validação da FK composta (tenant_id, customer_id):
        // Tentativa de inserir contato ou endereço com tenant diferente do cliente deve FALHAR
        sqlx::query("INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at) VALUES ('t2', 't2', 'Outra', 'outra', ?, ?)")
            .bind(now).bind(now).execute(&pool).await.expect("insert tenant t2");

        let err_contact = sqlx::query("INSERT INTO customer_contact (id, tenant_id, customer_id, name, email, is_primary, created_at, updated_at) VALUES ('cc_inv', 't2', 'c1', 'Invasor', 'inv@ex.com', 0, ?, ?)")
            .bind(now).bind(now).execute(&pool).await;
        assert!(
            err_contact.is_err(),
            "Inserir contato com tenant diferente do cliente deve falhar por FK composta"
        );

        let err_address = sqlx::query("INSERT INTO customer_address (id, tenant_id, customer_id, label, street, number, neighborhood, city, state, postal_code, is_primary, created_at, updated_at) VALUES ('ca_inv', 't2', 'c1', 'Invasor', 'Rua B', '20', 'Bairro', 'SP', 'SP', '01001000', 0, ?, ?)")
            .bind(now).bind(now).execute(&pool).await;
        assert!(
            err_address.is_err(),
            "Inserir endereço com tenant diferente do cliente deve falhar por FK composta"
        );
    }

    #[tokio::test]
    async fn test_store_atomic_swap_of_primary_contact_and_address() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao inicializar banco em memória");
        let store = SqliteStore::new(pool.clone()).into_bundle();

        let tenant_id = "tenant-swap-001";
        let now = chrono::Utc::now().to_rfc3339();

        let tenant = Tenant {
            id: tenant_id.to_string(),
            tenant_id: tenant_id.to_string(),
            name: "Empresa Swap".to_string(),
            slug: "empresa-swap".to_string(),
            document_number: None,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };
        store.tenants.create(&tenant).await.expect("create tenant");

        let cust_id = "cust-swap-1";
        let customer = Customer {
            id: cust_id.to_string(),
            tenant_id: tenant_id.to_string(),
            person_type: PersonType::Individual,
            name: "Cliente Swap".to_string(),
            trade_name: None,
            document_type: DocumentType::Cpf,
            document_number: Some("52998224725".to_string()),
            state_registration: None,
            municipal_registration: None,
            notes: None,
            active: true,
            is_customer: true,
            is_supplier: false,
            search_text: "cliente swap".to_string(),
            name_sort: "cliente swap".to_string(),
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };

        let contact_a = CustomerContact {
            id: "ct-swap-a".to_string(),
            tenant_id: tenant_id.to_string(),
            customer_id: cust_id.to_string(),
            name: "Contato A".to_string(),
            email: Some("a@swap.com".to_string()),
            phone: None,
            role: None,
            is_primary: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };
        let contact_b = CustomerContact {
            id: "ct-swap-b".to_string(),
            tenant_id: tenant_id.to_string(),
            customer_id: cust_id.to_string(),
            name: "Contato B".to_string(),
            email: Some("b@swap.com".to_string()),
            phone: None,
            role: None,
            is_primary: false,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };

        let addr_a = CustomerAddress {
            id: "ad-swap-a".to_string(),
            tenant_id: tenant_id.to_string(),
            customer_id: cust_id.to_string(),
            label: "Endereço A".to_string(),
            street: "Rua A".to_string(),
            number: "10".to_string(),
            complement: None,
            neighborhood: "Centro".to_string(),
            city: "SP".to_string(),
            state: "SP".to_string(),
            postal_code: "01001000".to_string(),
            country: "BR".to_string(),
            is_primary: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };
        let addr_b = CustomerAddress {
            id: "ad-swap-b".to_string(),
            tenant_id: tenant_id.to_string(),
            customer_id: cust_id.to_string(),
            label: "Endereço B".to_string(),
            street: "Rua B".to_string(),
            number: "20".to_string(),
            complement: None,
            neighborhood: "Centro".to_string(),
            city: "SP".to_string(),
            state: "SP".to_string(),
            postal_code: "01001000".to_string(),
            country: "BR".to_string(),
            is_primary: false,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };

        store
            .customers
            .create(
                &customer,
                &[contact_a.clone(), contact_b.clone()],
                &[addr_a.clone(), addr_b.clone()],
                &[],
            )
            .await
            .expect("create customer");

        // Troca atômica de principal: Contact B vem ANTES de A no slice e é marcado como is_primary: true
        // Address B vem ANTES de A e é marcado como is_primary: true
        let mut new_contact_b = contact_b.clone();
        new_contact_b.is_primary = true;
        let mut new_contact_a = contact_a.clone();
        new_contact_a.is_primary = false;

        let mut new_addr_b = addr_b.clone();
        new_addr_b.is_primary = true;
        let mut new_addr_a = addr_a.clone();
        new_addr_a.is_primary = false;

        let swap_res = store
            .customers
            .update(
                &customer,
                &[new_contact_b, new_contact_a],
                &[new_addr_b, new_addr_a],
                &[],
            )
            .await;
        assert!(
            swap_res.is_ok(),
            "Troca atômica de contatos e endereços principais na mesma transação deve funcionar sem violar índice parcial: {:?}",
            swap_res
        );

        let details = store
            .customers
            .find_by_id(tenant_id, cust_id)
            .await
            .expect("find")
            .expect("exists");
        let found_a = details
            .contacts
            .iter()
            .find(|c| c.id == "ct-swap-a")
            .unwrap();
        let found_b = details
            .contacts
            .iter()
            .find(|c| c.id == "ct-swap-b")
            .unwrap();
        assert!(!found_a.is_primary);
        assert!(found_b.is_primary);

        let found_ad_a = details
            .addresses
            .iter()
            .find(|a| a.id == "ad-swap-a")
            .unwrap();
        let found_ad_b = details
            .addresses
            .iter()
            .find(|a| a.id == "ad-swap-b")
            .unwrap();
        assert!(!found_ad_a.is_primary);
        assert!(found_ad_b.is_primary);
    }

    #[tokio::test]
    async fn test_store_update_soft_deletes_contact_and_creates_new_primary() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao inicializar banco em memória");
        let store = SqliteStore::new(pool.clone()).into_bundle();

        let tenant_id = "tenant-soft-001";
        let now = chrono::Utc::now().to_rfc3339();

        let tenant = Tenant {
            id: tenant_id.to_string(),
            tenant_id: tenant_id.to_string(),
            name: "Empresa Soft".to_string(),
            slug: "empresa-soft".to_string(),
            document_number: None,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };
        store.tenants.create(&tenant).await.expect("create tenant");

        let cust_id = "cust-soft-1";
        let customer = Customer {
            id: cust_id.to_string(),
            tenant_id: tenant_id.to_string(),
            person_type: PersonType::Individual,
            name: "Cliente Soft".to_string(),
            trade_name: None,
            document_type: DocumentType::Cpf,
            document_number: Some("52998224725".to_string()),
            state_registration: None,
            municipal_registration: None,
            notes: None,
            active: true,
            is_customer: true,
            is_supplier: false,
            search_text: "cliente soft".to_string(),
            name_sort: "cliente soft".to_string(),
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };

        let contact_old = CustomerContact {
            id: "ct-old".to_string(),
            tenant_id: tenant_id.to_string(),
            customer_id: cust_id.to_string(),
            name: "Antigo".to_string(),
            email: Some("antigo@ex.com".to_string()),
            phone: None,
            role: None,
            is_primary: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };

        store
            .customers
            .create(&customer, &[contact_old], &[], &[])
            .await
            .expect("create");

        // Atualização passando novo contato C (não inclui ct-old, provocando soft delete)
        let contact_new = CustomerContact {
            id: "ct-new".to_string(),
            tenant_id: tenant_id.to_string(),
            customer_id: cust_id.to_string(),
            name: "Novo".to_string(),
            email: Some("novo@ex.com".to_string()),
            phone: None,
            role: None,
            is_primary: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };

        store
            .customers
            .update(&customer, &[contact_new], &[], &[])
            .await
            .expect("update");

        let details = store
            .customers
            .find_by_id(tenant_id, cust_id)
            .await
            .expect("find")
            .expect("exists");
        assert_eq!(details.contacts.len(), 1);
        assert_eq!(details.contacts[0].id, "ct-new");
        assert!(details.contacts[0].is_primary);

        // Verifica no banco cru que ct-old teve soft delete executado
        let row_old = sqlx::query("SELECT deleted_at FROM customer_contact WHERE id = 'ct-old'")
            .fetch_one(&pool)
            .await
            .expect("fetch old");
        let del: Option<String> = row_old.get("deleted_at");
        assert!(
            del.is_some(),
            "Contato removido da lista deve ter deleted_at preenchido"
        );
    }

    #[tokio::test]
    async fn test_store_customer_tenant_isolation() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao inicializar banco em memória");
        let store = SqliteStore::new(pool.clone()).into_bundle();

        let now = chrono::Utc::now().to_rfc3339();

        for tid in ["tenant-iso-1", "tenant-iso-2"] {
            store
                .tenants
                .create(&Tenant {
                    id: tid.to_string(),
                    tenant_id: tid.to_string(),
                    name: format!("Empresa {tid}"),
                    slug: tid.to_string(),
                    document_number: None,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    deleted_at: None,
                    created_by: None,
                })
                .await
                .expect("create tenant");
        }

        let customer1 = Customer {
            id: "cust-iso-1".to_string(),
            tenant_id: "tenant-iso-1".to_string(),
            person_type: PersonType::Individual,
            name: "Cliente Tenant 1".to_string(),
            trade_name: None,
            document_type: DocumentType::Cpf,
            document_number: Some("52998224725".to_string()),
            state_registration: None,
            municipal_registration: None,
            notes: None,
            active: true,
            is_customer: true,
            is_supplier: false,
            search_text: "cliente tenant 1".to_string(),
            name_sort: "cliente tenant 1".to_string(),
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };

        store
            .customers
            .create(&customer1, &[], &[], &[])
            .await
            .expect("create cust1");

        // 1. find_by_id isolado por tenant
        assert!(store
            .customers
            .find_by_id("tenant-iso-2", "cust-iso-1")
            .await
            .unwrap()
            .is_none());
        assert!(store
            .customers
            .find_by_id("tenant-iso-1", "cust-iso-1")
            .await
            .unwrap()
            .is_some());

        // 2. find_by_document isolado por tenant (Tenant 2 não enxerga documento de Tenant 1)
        assert!(store
            .customers
            .find_by_document("tenant-iso-2", DocumentType::Cpf, "52998224725")
            .await
            .unwrap()
            .is_none());
        assert!(store
            .customers
            .find_by_document("tenant-iso-1", DocumentType::Cpf, "52998224725")
            .await
            .unwrap()
            .is_some());

        // 3. list isolado por tenant
        let list_t2 = store
            .customers
            .list(
                "tenant-iso-2",
                &CustomerFilter {
                    query: None,
                    person_type: None,
                    role_filter: eventrent_core::domain::CustomerRoleFilter::All,
                    cursor: None,
                    limit: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(list_t2.items.len(), 0);

        let list_t1 = store
            .customers
            .list(
                "tenant-iso-1",
                &CustomerFilter {
                    query: None,
                    person_type: None,
                    role_filter: eventrent_core::domain::CustomerRoleFilter::All,
                    cursor: None,
                    limit: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(list_t1.items.len(), 1);

        // 4. set_active em outro tenant não afeta tenant-iso-1
        store
            .customers
            .set_active("tenant-iso-2", "cust-iso-1", false, &now)
            .await
            .unwrap();
        let c1_still_active = store
            .customers
            .find_by_id("tenant-iso-1", "cust-iso-1")
            .await
            .unwrap()
            .unwrap();
        assert!(c1_still_active.customer.active);

        // 5. soft_delete em outro tenant não afeta tenant-iso-1
        store
            .customers
            .soft_delete("tenant-iso-2", "cust-iso-1", &now)
            .await
            .unwrap();
        let c1_still_exists = store
            .customers
            .find_by_id("tenant-iso-1", "cust-iso-1")
            .await
            .unwrap();
        assert!(c1_still_exists.is_some());
    }

    #[tokio::test]
    async fn test_store_suppliers_roles_categories_fk_and_isolation() {
        let pool = init_memory_db()
            .await
            .expect("Falha ao inicializar banco em memória");
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let now = Utc::now().to_rfc3339();

        for tid in ["tenant-sup-1", "tenant-sup-2"] {
            store
                .tenants
                .create(&Tenant {
                    id: tid.to_string(),
                    tenant_id: tid.to_string(),
                    name: format!("Empresa {tid}"),
                    slug: tid.to_string(),
                    document_number: None,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    deleted_at: None,
                    created_by: None,
                })
                .await
                .unwrap();
        }

        // 1. Cria fornecedor puro no tenant 1 com 2 categorias
        let supplier = Customer {
            id: "sup-1".to_string(),
            tenant_id: "tenant-sup-1".to_string(),
            person_type: PersonType::Legal,
            name: "Locadora Parceira Ltda".to_string(),
            trade_name: None,
            document_type: DocumentType::None,
            document_number: None,
            state_registration: None,
            municipal_registration: None,
            notes: None,
            active: true,
            is_customer: false,
            is_supplier: true,
            search_text: "locadora parceira ltda".to_string(),
            name_sort: "locadora parceira ltda".to_string(),
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: None,
        };
        let cats = vec![
            eventrent_core::domain::SupplierCategory::Sublocacao,
            eventrent_core::domain::SupplierCategory::Transporte,
        ];
        store
            .customers
            .create(&supplier, &[], &[], &cats)
            .await
            .unwrap();

        let loaded = store
            .customers
            .find_by_id("tenant-sup-1", "sup-1")
            .await
            .unwrap()
            .expect("Fornecedor deve existir no tenant 1");
        assert!(!loaded.customer.is_customer);
        assert!(loaded.customer.is_supplier);
        assert_eq!(loaded.supplier_categories.len(), 2);

        // 2. Atualiza categorias (remove Transporte, adiciona Manutencao e mantém Sublocacao)
        let new_cats = vec![
            eventrent_core::domain::SupplierCategory::Sublocacao,
            eventrent_core::domain::SupplierCategory::Manutencao,
        ];
        store
            .customers
            .update(&supplier, &[], &[], &new_cats)
            .await
            .unwrap();
        let reloaded = store
            .customers
            .find_by_id("tenant-sup-1", "sup-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.supplier_categories.len(), 2);
        assert!(reloaded
            .supplier_categories
            .contains(&eventrent_core::domain::SupplierCategory::Manutencao));
        assert!(!reloaded
            .supplier_categories
            .contains(&eventrent_core::domain::SupplierCategory::Transporte));

        // 3. Filtro por papel (Supplier encontra, Customer não encontra)
        let sup_list = store
            .customers
            .list(
                "tenant-sup-1",
                &CustomerFilter {
                    role_filter: eventrent_core::domain::CustomerRoleFilter::Supplier,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(sup_list.items.len(), 1);

        let cust_list = store
            .customers
            .list(
                "tenant-sup-1",
                &CustomerFilter {
                    role_filter: eventrent_core::domain::CustomerRoleFilter::Customer,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(cust_list.items.len(), 0);

        // 4. Isolamento por tenant
        let sup_list_t2 = store
            .customers
            .list(
                "tenant-sup-2",
                &CustomerFilter {
                    role_filter: eventrent_core::domain::CustomerRoleFilter::Supplier,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(sup_list_t2.items.len(), 0);

        // 5. CHECK (is_customer = 1 OR is_supplier = 1) no banco
        let check_err = sqlx::query(
            "INSERT INTO customer (id, tenant_id, person_type, name, is_customer, is_supplier, search_text, name_sort, created_at, updated_at) VALUES ('bad-role', 'tenant-sup-1', 'legal', 'Sem Papel', 0, 0, 'sem papel', 'sem papel', ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            check_err.is_err(),
            "CHECK deve impedir cadastro sem cliente e sem fornecedor"
        );

        // 6. FK composta (tenant_id, customer_id) em customer_supplier_category
        let fk_err = sqlx::query(
            "INSERT INTO customer_supplier_category (id, tenant_id, customer_id, category, created_at, updated_at) VALUES ('cat-cross', 'tenant-sup-2', 'sup-1', 'sublocacao', ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            fk_err.is_err(),
            "FK composta deve impedir categoria com tenant diferente do cliente"
        );
    }

    #[tokio::test]
    async fn test_store_venues_fk_unique_spaces_contacts_and_isolation() {
        use eventrent_core::domain::{
            CreateVenueInput, SessionInfo, UpdateVenueInput, VenueContactInput, VenueFilter,
            VenueSpaceInput,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let services = CoreServices::new(store.clone());
        let now = Utc::now().to_rfc3339();

        // Cria dois tenants distintos
        for tid in ["tenant-v1", "tenant-v2"] {
            store
                .tenants
                .create(&Tenant {
                    id: tid.to_string(),
                    tenant_id: tid.to_string(),
                    name: format!("Empresa {tid}"),
                    slug: tid.to_string(),
                    document_number: None,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    deleted_at: None,
                    created_by: None,
                })
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO role (id, tenant_id, name, slug, is_system, created_at, updated_at) VALUES ('role-owner-v1', 'tenant-v1', 'Proprietário', 'owner', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, role_id, name, email, password_hash, active, created_at, updated_at) VALUES ('user-owner-v1', 'tenant-v1', 'role-owner-v1', 'Owner V1', 'owner@v1.com', 'hash', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let owner_session_t1 = SessionInfo {
            user_id: "user-owner-v1".to_string(),
            tenant_id: "tenant-v1".to_string(),
            name: "Owner V1".to_string(),
            email: "owner@v1.com".to_string(),
            role_id: "role-owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "owner".to_string(),
            permissions: vec!["venue:read".to_string(), "venue:manage".to_string()],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 30,
            auth_epoch: 0,
        };

        let tech_session_t1 = SessionInfo {
            permissions: vec!["venue:read".to_string()],
            role_slug: "technician".to_string(),
            ..owner_session_t1.clone()
        };

        let owner_session_t2 = SessionInfo {
            tenant_id: "tenant-v2".to_string(),
            ..owner_session_t1.clone()
        };

        // 1. Técnico não pode criar local (Forbidden)
        let created_by_tech = services
            .create_venue(
                &tech_session_t1,
                &CreateVenueInput {
                    name: "Bloqueado".to_string(),
                    street: None,
                    number: None,
                    complement: None,
                    neighborhood: None,
                    city: None,
                    state: None,
                    postal_code: None,
                    country: "BR".to_string(),
                    parking_notes: None,
                    loading_dock_notes: None,
                    access_hours: None,
                    internal_transfer_minutes: None,
                    notes: None,
                    spaces: vec![],
                    contacts: vec![],
                },
            )
            .await;
        assert!(matches!(created_by_tech, Err(CoreError::Forbidden(_))));

        // 2. Cria Riocentro com 2 espaços e 1 contato
        let created = services
            .create_venue(
                &owner_session_t1,
                &CreateVenueInput {
                    name: "Riocentro".to_string(),
                    street: Some("Av. Salvador Allende".to_string()),
                    number: Some("6555".to_string()),
                    complement: None,
                    neighborhood: Some("Barra da Tijuca".to_string()),
                    city: Some("Rio de Janeiro".to_string()),
                    state: Some("RJ".to_string()),
                    postal_code: Some("22783115".to_string()),
                    country: "BR".to_string(),
                    parking_notes: None,
                    loading_dock_notes: None,
                    access_hours: None,
                    internal_transfer_minutes: None,
                    notes: None,
                    spaces: vec![
                        VenueSpaceInput {
                            id: Some("id-forjado".to_string()),
                            name: "Pavilhão 1".to_string(),
                            capacity_people: Some(3000),
                            area_sqm: Some(12000.0),
                            ceiling_height_m: Some(12.0),
                            power_available: Some("380V".to_string()),
                            loading_access: None,
                            rigging_points: None,
                            acoustics_notes: None,
                            setup_hours_notes: None,
                            noise_restrictions_notes: None,
                            load_dimensions_notes: None,
                            notes: None,
                            active: true,
                            sort_order: 0,
                        },
                        VenueSpaceInput {
                            id: None,
                            name: "Pavilhão 2".to_string(),
                            capacity_people: Some(5000),
                            area_sqm: None,
                            ceiling_height_m: None,
                            power_available: None,
                            loading_access: None,
                            rigging_points: None,
                            acoustics_notes: None,
                            setup_hours_notes: None,
                            noise_restrictions_notes: None,
                            load_dimensions_notes: None,
                            notes: None,
                            active: true,
                            sort_order: 1,
                        },
                    ],
                    contacts: vec![VenueContactInput {
                        id: None,
                        name: "Marcos Doca".to_string(),
                        email: Some("doca@riocentro.com.br".to_string()),
                        phone: Some("21999887766".to_string()),
                        role: Some("Operações".to_string()),
                        is_primary: false,
                    }],
                },
            )
            .await
            .unwrap();

        assert_eq!(created.spaces.len(), 2);
        assert_ne!(
            created.spaces[0].id, "id-forjado",
            "ID enviado na criação deve ser ignorado"
        );
        assert!(created.contacts[0].is_primary);
        assert_eq!(created.contacts[0].phone.as_deref(), Some("+5521999887766"));

        let p1_id = created.spaces[0].id.clone();

        // 3. Técnico pode ler e listar
        let read_by_tech = services
            .get_venue(&tech_session_t1, &created.venue.id)
            .await
            .unwrap();
        assert_eq!(read_by_tech.spaces.len(), 2);

        // 4. Atualização preserva ID estável de Pavilhão 1, remove Pavilhão 2 e adiciona Pavilhão 3
        let updated = services
            .update_venue(
                &owner_session_t1,
                &UpdateVenueInput {
                    id: created.venue.id.clone(),
                    name: "Riocentro".to_string(),
                    street: created.venue.street.clone(),
                    number: created.venue.number.clone(),
                    complement: None,
                    neighborhood: created.venue.neighborhood.clone(),
                    city: created.venue.city.clone(),
                    state: created.venue.state.clone(),
                    postal_code: created.venue.postal_code.clone(),
                    country: "BR".to_string(),
                    parking_notes: None,
                    loading_dock_notes: None,
                    access_hours: None,
                    internal_transfer_minutes: Some(0),
                    notes: None,
                    spaces: vec![
                        VenueSpaceInput {
                            id: Some(p1_id.clone()),
                            name: "Pavilhão 1 Atualizado".to_string(),
                            capacity_people: Some(3500),
                            area_sqm: None,
                            ceiling_height_m: None,
                            power_available: None,
                            loading_access: None,
                            rigging_points: None,
                            acoustics_notes: None,
                            setup_hours_notes: None,
                            noise_restrictions_notes: None,
                            load_dimensions_notes: None,
                            notes: None,
                            active: true,
                            sort_order: 0,
                        },
                        VenueSpaceInput {
                            id: None,
                            name: "Pavilhão 3".to_string(),
                            capacity_people: Some(2000),
                            area_sqm: None,
                            ceiling_height_m: None,
                            power_available: None,
                            loading_access: None,
                            rigging_points: None,
                            acoustics_notes: None,
                            setup_hours_notes: None,
                            noise_restrictions_notes: None,
                            load_dimensions_notes: None,
                            notes: None,
                            active: true,
                            sort_order: 1,
                        },
                    ],
                    contacts: vec![],
                    expected_updated_at: created.venue.updated_at.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.spaces[0].id, p1_id);
        assert_eq!(updated.spaces[0].name, "Pavilhão 1 Atualizado");
        assert_eq!(updated.spaces.len(), 2);

        // Concorrência otimista: usar updated_at antigo deve retornar Conflict
        let conflict = services
            .update_venue(
                &owner_session_t1,
                &UpdateVenueInput {
                    id: created.venue.id.clone(),
                    name: "Riocentro".to_string(),
                    street: None,
                    number: None,
                    complement: None,
                    neighborhood: None,
                    city: None,
                    state: None,
                    postal_code: None,
                    country: "BR".to_string(),
                    parking_notes: None,
                    loading_dock_notes: None,
                    access_hours: None,
                    internal_transfer_minutes: None,
                    notes: None,
                    spaces: vec![],
                    contacts: vec![],
                    expected_updated_at: created.venue.updated_at.clone(),
                },
            )
            .await;
        assert!(matches!(conflict, Err(CoreError::Conflict(_))));

        // 5. Isolamento multi-tenant
        assert!(matches!(
            services
                .get_venue(&owner_session_t2, &created.venue.id)
                .await,
            Err(CoreError::NotFound(_))
        ));
        let t2_list = services
            .list_venues(&owner_session_t2, &VenueFilter::default())
            .await
            .unwrap();
        assert_eq!(t2_list.items.len(), 0);

        // 5b. Limites de busca em list_venues (100 caracteres e 8 termos)
        let too_long_query = services
            .list_venues(
                &owner_session_t1,
                &VenueFilter {
                    query: Some("a".repeat(101)),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(too_long_query, Err(CoreError::Validation(_))));

        let too_many_terms = services
            .list_venues(
                &owner_session_t1,
                &VenueFilter {
                    query: Some("t1 t2 t3 t4 t5 t6 t7 t8 t9".to_string()),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(too_many_terms, Err(CoreError::Validation(_))));

        // 6. FK composta no banco impede venue_space / venue_contact com tenant divergente
        let fk_space_err = sqlx::query(
            "INSERT INTO venue_space (id, tenant_id, venue_id, name, name_normalized, active, sort_order, created_at, updated_at) VALUES ('sp-cross', 'tenant-v2', ?, 'Invasor', 'invasor', 1, 0, ?, ?)",
        )
        .bind(&created.venue.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(fk_space_err.is_err());

        let fk_contact_err = sqlx::query(
            "INSERT INTO venue_contact (id, tenant_id, venue_id, name, is_primary, created_at, updated_at) VALUES ('ct-cross', 'tenant-v2', ?, 'Invasor', 0, ?, ?)",
        )
        .bind(&created.venue.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(fk_contact_err.is_err());
    }

    #[tokio::test]
    async fn test_store_allocation_settings_idempotent_and_rbac() {
        use eventrent_core::domain::{SessionInfo, UpdateAllocationSettingsInput};

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let services = CoreServices::new(store.clone());
        let now = Utc::now().to_rfc3339();

        store
            .tenants
            .create(&Tenant {
                id: "tenant-set-1".to_string(),
                tenant_id: "tenant-set-1".to_string(),
                name: "Empresa Config".to_string(),
                slug: "empresa-config".to_string(),
                document_number: None,
                created_at: now.clone(),
                updated_at: now.clone(),
                deleted_at: None,
                created_by: None,
            })
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO role (id, tenant_id, name, slug, is_system, created_at, updated_at) VALUES ('role-owner-set1', 'tenant-set-1', 'Proprietário', 'owner', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, role_id, name, email, password_hash, active, created_at, updated_at) VALUES ('user-set-1', 'tenant-set-1', 'role-owner-set1', 'Owner', 'owner@set.com', 'hash', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let owner_session = SessionInfo {
            user_id: "user-set-1".to_string(),
            tenant_id: "tenant-set-1".to_string(),
            name: "Owner".to_string(),
            email: "owner@set.com".to_string(),
            role_id: "role-owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "owner".to_string(),
            permissions: vec!["settings:read".to_string(), "settings:manage".to_string()],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 30,
            auth_epoch: 0,
        };

        let readonly_session = SessionInfo {
            permissions: vec!["settings:read".to_string()],
            ..owner_session.clone()
        };

        // 1. Primeira leitura devolve defaults em memória SEM gravar nada no banco
        let s1 = services
            .get_allocation_settings(&readonly_session)
            .await
            .unwrap();
        assert_eq!(s1.changeover_minutes, 30);
        assert_eq!(s1.internal_transfer_minutes, 20);
        assert_eq!(s1.external_transfer_minutes, 60);

        let count_after_read: i64 =
            sqlx::query("SELECT COUNT(*) as total FROM tenant_setting WHERE tenant_id = ?")
                .bind("tenant-set-1")
                .fetch_one(&pool)
                .await
                .unwrap()
                .get("total");
        assert_eq!(
            count_after_read, 0,
            "get_allocation_settings não pode gravar no banco quando chave está ausente"
        );

        // Chave antiga no banco deve ser ignorada silenciosamente
        sqlx::query(
            "INSERT INTO tenant_setting (id, tenant_id, setting_key, setting_value, updated_at) VALUES ('old-1', 'tenant-set-1', 'allocation.default_setup_minutes', '99', ?)",
        )
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let internal_s1 = services
            .get_allocation_settings_for_tenant("tenant-set-1")
            .await
            .unwrap();
        assert_eq!(s1, internal_s1);

        // 2. Sem settings:manage não pode alterar
        let forbidden = services
            .update_allocation_settings(
                &readonly_session,
                &UpdateAllocationSettingsInput {
                    changeover_minutes: 45,
                    internal_transfer_minutes: 25,
                    external_transfer_minutes: 120,
                },
            )
            .await;
        assert!(matches!(forbidden, Err(CoreError::Forbidden(_))));

        // 3. Com settings:manage atualiza e persiste
        let updated = services
            .update_allocation_settings(
                &owner_session,
                &UpdateAllocationSettingsInput {
                    changeover_minutes: 45,
                    internal_transfer_minutes: 25,
                    external_transfer_minutes: 120,
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.changeover_minutes, 45);
        assert_eq!(updated.internal_transfer_minutes, 25);
        assert_eq!(updated.external_transfer_minutes, 120);

        let reloaded = services
            .get_allocation_settings(&readonly_session)
            .await
            .unwrap();
        assert_eq!(reloaded, updated);

        // 4. Toda alteração em update_allocation_settings gera audit_log na mesma transação
        let audit_rows = sqlx::query(
            "SELECT action, entity_type, entity_id, summary FROM audit_log WHERE tenant_id = ? AND action = 'settings.allocation_updated'",
        )
        .bind("tenant-set-1")
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(audit_rows.len(), 1);
        let summary: String = audit_rows[0].get("summary");
        assert!(summary.contains("virada=45min"));
        assert!(summary.contains("deslocamento_interno=25min"));
        assert!(summary.contains("deslocamento_externo=120min"));

        // 5. Valor inválido no banco (não numérico ou acima do limite) cai para o padrão em memória com aviso no log
        sqlx::query(
            "UPDATE tenant_setting SET setting_value = 'nao-numerico' WHERE tenant_id = ? AND setting_key = 'allocation.changeover_minutes'",
        )
        .bind("tenant-set-1")
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE tenant_setting SET setting_value = '999' WHERE tenant_id = ? AND setting_key = 'allocation.external_transfer_minutes'",
        )
        .bind("tenant-set-1")
        .execute(&pool)
        .await
        .unwrap();

        let fallback = services
            .get_allocation_settings_for_tenant("tenant-set-1")
            .await
            .unwrap();
        assert_eq!(fallback.changeover_minutes, 30);
        assert_eq!(fallback.internal_transfer_minutes, 25);
        assert_eq!(fallback.external_transfer_minutes, 60);
    }

    #[tokio::test]
    async fn test_store_catalog_crud_inheritance_rbac_and_isolation() {
        use eventrent_core::{
            AttributeValueInput, CatalogListFilter, ControlMode, CreateBrandInput,
            CreateEquipmentModelInput, SessionInfo, UpdateEquipmentModelInput, VoltageOption,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone());
        let services = CoreServices::new(store.into_bundle());

        for tid in ["tenant-cat-a", "tenant-cat-b"] {
            services
                .stores
                .tenants
                .create(&Tenant {
                    id: tid.to_string(),
                    tenant_id: tid.to_string(),
                    name: format!("Empresa {tid}"),
                    slug: tid.to_string(),
                    document_number: None,
                    created_at: Utc::now().to_rfc3339(),
                    updated_at: Utc::now().to_rfc3339(),
                    deleted_at: None,
                    created_by: None,
                })
                .await
                .unwrap();
        }

        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO role (id, tenant_id, name, slug, is_system, created_at, updated_at) VALUES ('role-cat-a', 'tenant-cat-a', 'Estoque', 'warehouse', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, role_id, name, email, password_hash, active, created_at, updated_at) VALUES ('u-wh-a', 'tenant-cat-a', 'role-cat-a', 'Estoque A', 'u-wh-a@test.com', 'hash', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let mk_session = |uid: &str, tid: &str, perms: &[&str]| {
            let now = Utc::now().to_rfc3339();
            SessionInfo {
                user_id: uid.to_string(),
                tenant_id: tid.to_string(),
                name: uid.to_string(),
                email: format!("{uid}@test.com"),
                role_id: "role-id".to_string(),
                role_name: "Role".to_string(),
                role_slug: "custom".to_string(),
                permissions: perms.iter().map(|s| s.to_string()).collect(),
                authenticated_at: now.clone(),
                last_activity_at: now,
                inactivity_timeout_minutes: 30,
                auth_epoch: 0,
            }
        };

        let warehouse_a = mk_session(
            "u-wh-a",
            "tenant-cat-a",
            &["catalog:read", "catalog:manage"],
        );
        let tech_a = mk_session("u-tech-a", "tenant-cat-a", &["catalog:read"]);
        let finance_a = mk_session("u-fin-a", "tenant-cat-a", &["customer:read"]);
        let warehouse_b = mk_session(
            "u-wh-b",
            "tenant-cat-b",
            &["catalog:read", "catalog:manage"],
        );

        // 1. RBAC: Financeiro sem catalog:read recebe Forbidden
        assert!(matches!(
            services.list_brands(&finance_a, false).await,
            Err(CoreError::Forbidden(_))
        ));
        assert!(matches!(
            services
                .list_equipment_models(&finance_a, &CatalogListFilter::default())
                .await,
            Err(CoreError::Forbidden(_))
        ));

        // 2. RBAC: Técnico (somente catalog:read) não pode carregar sugeridas nem criar marca
        assert!(matches!(
            services.load_suggested_catalog_categories(&tech_a).await,
            Err(CoreError::Forbidden(_))
        ));
        assert!(matches!(
            services
                .create_brand(
                    &tech_a,
                    &CreateBrandInput {
                        name: "Shure".to_string(),
                        active: true
                    }
                )
                .await,
            Err(CoreError::Forbidden(_))
        ));

        // 3. Carga sugerida idempotente pelo Estoque (warehouse_a)
        let first_load = services
            .load_suggested_catalog_categories(&warehouse_a)
            .await
            .unwrap();
        assert!(first_load.categories_created >= 10);
        assert!(first_load.attributes_created >= 10);

        let second_load = services
            .load_suggested_catalog_categories(&warehouse_a)
            .await
            .unwrap();
        assert_eq!(second_load.categories_created, 0);
        assert_eq!(second_load.attributes_created, 0);

        // 4. Herança: "Mesas de som" herda "impedancia_ohms" de "Áudio" + próprios "canais" e "protocolo_digital"
        let tree = services.list_categories_tree(&tech_a, false).await.unwrap();
        let audio = tree
            .iter()
            .find(|i| i.category.name == "Áudio")
            .expect("Áudio");
        assert!(
            tree.iter().any(|i| i.category.name == "DJ"),
            "Deve incluir raiz DJ"
        );
        assert!(
            tree.iter().any(|i| i.category.name == "Players (CDJ)"),
            "Deve incluir Players (CDJ)"
        );
        assert!(
            tree.iter().any(|i| i.category.name == "Mixers DJ"),
            "Deve incluir Mixers DJ"
        );
        assert!(
            tree.iter().any(|i| i.category.name == "Controladoras DJ"),
            "Deve incluir Controladoras DJ"
        );
        assert!(
            tree.iter().any(|i| i.category.name == "Acessórios"),
            "Deve incluir raiz Acessórios"
        );
        assert!(
            tree.iter()
                .any(|i| i.category.name == "Pedestais e suportes"),
            "Deve incluir Pedestais e suportes"
        );
        assert!(
            tree.iter().any(|i| i.category.name == "Cases e racks"),
            "Deve incluir Cases e racks"
        );
        assert!(
            tree.iter()
                .any(|i| i.category.name == "Fitas e consumíveis"),
            "Deve incluir Fitas e consumíveis"
        );
        let mesas = tree
            .iter()
            .find(|i| i.category.name == "Mesas de som")
            .expect("Mesas de som");
        let effective = services
            .get_category_effective_attributes(&tech_a, &mesas.category.id)
            .await
            .unwrap();
        let canais_def = effective
            .iter()
            .find(|a| a.definition.field_key == "canais")
            .expect("canais");
        let impedancia_def = effective
            .iter()
            .find(|a| a.definition.field_key == "impedancia_ohms")
            .expect("impedancia_ohms herdada");
        assert!(!canais_def.is_inherited);
        assert!(impedancia_def.is_inherited);

        // 5. Criação de marca + modelo com atributos herdados e próprios + validação EAN/NCM
        let behringer = services
            .create_brand(
                &warehouse_a,
                &CreateBrandInput {
                    name: "Behringer".to_string(),
                    active: true,
                },
            )
            .await
            .unwrap();

        let created = services
            .create_equipment_model(
                &warehouse_a,
                &CreateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(behringer.id.clone()),
                    name: "X32 Compact".to_string(),
                    model_code: Some("X32C".to_string()),
                    sku: Some("AUD-X32C".to_string()),
                    ean: Some("7891000315507".to_string()),
                    ncm: Some("8543.70.99".to_string()),
                    description: Some("Console digital 32 canais".to_string()),
                    control_mode: ControlMode::Serialized,
                    weight_kg: Some(15.4),
                    length_cm: Some(62.5),
                    width_cm: Some(50.6),
                    height_cm: Some(21.5),
                    power_watts: Some(120),
                    voltage: Some(VoltageOption::Bivolt),
                    amperage: Some(1.5),
                    requires_case: true,
                    units_per_case: Some(1),
                    daily_rate_cents: Some(35_000),
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![
                        AttributeValueInput {
                            definition_id: canais_def.definition.id.clone(),
                            value_text: None,
                            value_number: Some(32.0),
                            value_bool: None,
                        },
                        AttributeValueInput {
                            definition_id: impedancia_def.definition.id.clone(),
                            value_text: None,
                            value_number: Some(600.0),
                            value_bool: None,
                        },
                    ],
                },
            )
            .await
            .unwrap();
        assert_eq!(created.attribute_values.len(), 2);
        assert_eq!(created.model.ncm.as_deref(), Some("85437099"));

        // 6. Filtro por categoria pai ("Áudio") retorna modelo em subcategoria ("Mesas de som")
        let list_by_audio = services
            .list_equipment_models(
                &tech_a,
                &CatalogListFilter {
                    category_id: Some(audio.category.id.clone()),
                    limit: 50,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(list_by_audio.total_count, 1);
        assert_eq!(list_by_audio.items[0].model.id, created.model.id);

        // 7. Unicidade parcial de SKU e proteção de exclusão de categoria/marca com modelos
        assert!(matches!(
            services.delete_brand(&warehouse_a, &behringer.id).await,
            Err(CoreError::Conflict(_))
        ));
        assert!(matches!(
            services
                .delete_category(&warehouse_a, &mesas.category.id)
                .await,
            Err(CoreError::Conflict(_))
        ));
        assert!(matches!(
            services
                .delete_category(&warehouse_a, &audio.category.id)
                .await,
            Err(CoreError::Conflict(_))
        ));

        // 8. Concorrência otimista na atualização do modelo
        let stale_update = services
            .update_equipment_model(
                &warehouse_a,
                &created.model.id,
                &UpdateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(behringer.id.clone()),
                    name: "X32 Compact v2".to_string(),
                    model_code: Some("X32C".to_string()),
                    sku: Some("AUD-X32C".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: Some(40_000),
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                    expected_updated_at: "stale-ts".to_string(),
                },
            )
            .await;
        assert!(matches!(stale_update, Err(CoreError::Conflict(_))));

        // 8.1 Item 0.1: Proibir mudar data_type de atributo com valor preenchido e proibir remover opção de select em uso
        let proto_def = effective
            .iter()
            .find(|a| a.definition.field_key == "protocolo_digital")
            .expect("protocolo_digital");
        let change_type_err = services
            .update_attribute_definition(
                &warehouse_a,
                &canais_def.definition.id,
                &eventrent_core::UpdateAttributeDefinitionInput {
                    field_key: "canais".to_string(),
                    label: "Canais".to_string(),
                    data_type: eventrent_core::AttributeDataType::Boolean,
                    unit: None,
                    choices: vec![],
                    is_required: false,
                    sort_order: 1,
                    active: true,
                    expected_updated_at: canais_def.definition.updated_at.clone(),
                },
            )
            .await;
        match change_type_err {
            Err(CoreError::Conflict(msg)) => {
                assert!(msg.contains("1 modelo(s)"), "Mensagem: {msg}")
            }
            other => panic!("Esperava Conflict ao mudar data_type em uso, obteve {other:?}"),
        }

        // Preenche opção "Dante" no modelo e tenta remover "Dante" da lista
        let updated_with_dante = services
            .update_equipment_model(
                &warehouse_a,
                &created.model.id,
                &UpdateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(behringer.id.clone()),
                    name: "X32 Compact".to_string(),
                    model_code: Some("X32C".to_string()),
                    sku: Some("AUD-X32C".to_string()),
                    ean: Some("7891000315507".to_string()),
                    ncm: Some("85437099".to_string()),
                    description: Some("Console digital 32 canais".to_string()),
                    control_mode: ControlMode::Serialized,
                    weight_kg: Some(15.4),
                    length_cm: Some(62.5),
                    width_cm: Some(50.6),
                    height_cm: Some(21.5),
                    power_watts: Some(120),
                    voltage: Some(VoltageOption::Bivolt),
                    amperage: Some(1.5),
                    requires_case: true,
                    units_per_case: Some(1),
                    daily_rate_cents: Some(35_000),
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![
                        AttributeValueInput {
                            definition_id: canais_def.definition.id.clone(),
                            value_text: None,
                            value_number: Some(32.0),
                            value_bool: None,
                        },
                        AttributeValueInput {
                            definition_id: proto_def.definition.id.clone(),
                            value_text: Some("Dante".to_string()),
                            value_number: None,
                            value_bool: None,
                        },
                    ],
                    expected_updated_at: created.model.updated_at.clone(),
                },
            )
            .await
            .unwrap();
        let _ = updated_with_dante;

        let remove_dante_err = services
            .update_attribute_definition(
                &warehouse_a,
                &proto_def.definition.id,
                &eventrent_core::UpdateAttributeDefinitionInput {
                    field_key: "protocolo_digital".to_string(),
                    label: "Protocolo Digital".to_string(),
                    data_type: eventrent_core::AttributeDataType::Select,
                    unit: None,
                    choices: vec!["Analógica".to_string(), "AES50".to_string()],
                    is_required: false,
                    sort_order: 2,
                    active: true,
                    expected_updated_at: proto_def.definition.updated_at.clone(),
                },
            )
            .await;
        match remove_dante_err {
            Err(CoreError::Conflict(msg)) => assert!(msg.contains("Dante"), "Mensagem: {msg}"),
            other => panic!("Esperava Conflict ao remover opção em uso, obteve {other:?}"),
        }

        // Adicionar nova opção mantendo "Dante" é permitido
        let add_choice_ok = services
            .update_attribute_definition(
                &warehouse_a,
                &proto_def.definition.id,
                &eventrent_core::UpdateAttributeDefinitionInput {
                    field_key: "protocolo_digital".to_string(),
                    label: "Protocolo Digital".to_string(),
                    data_type: eventrent_core::AttributeDataType::Select,
                    unit: None,
                    choices: vec![
                        "Analógica".to_string(),
                        "Dante".to_string(),
                        "AES50".to_string(),
                        "MADI".to_string(),
                        "USB".to_string(),
                        "AVB".to_string(),
                    ],
                    is_required: false,
                    sort_order: 2,
                    active: true,
                    expected_updated_at: proto_def.definition.updated_at.clone(),
                },
            )
            .await;
        assert!(add_choice_ok.is_ok());

        // 8.2 Item 0.2: Proibir field_key duplicada entre categoria pai e filha e colisão ao mover subárvore
        let dup_ancestor_key = services
            .create_attribute_definition(
                &warehouse_a,
                &eventrent_core::CreateAttributeDefinitionInput {
                    category_id: mesas.category.id.clone(),
                    field_key: "impedancia_ohms".to_string(),
                    label: "Impedância Duplicada".to_string(),
                    data_type: eventrent_core::AttributeDataType::Number,
                    unit: Some("Ω".to_string()),
                    choices: vec![],
                    is_required: false,
                    sort_order: 10,
                    active: true,
                },
            )
            .await;
        assert!(matches!(dup_ancestor_key, Err(CoreError::Conflict(_))));

        let dup_descendant_key = services
            .create_attribute_definition(
                &warehouse_a,
                &eventrent_core::CreateAttributeDefinitionInput {
                    category_id: audio.category.id.clone(),
                    field_key: "canais".to_string(),
                    label: "Canais no Pai".to_string(),
                    data_type: eventrent_core::AttributeDataType::Number,
                    unit: Some("ch".to_string()),
                    choices: vec![],
                    is_required: false,
                    sort_order: 10,
                    active: true,
                },
            )
            .await;
        assert!(matches!(dup_descendant_key, Err(CoreError::Conflict(_))));

        // 8.3 Item 0.3: Renomear marca ou categoria recalcula search_text dos modelos afetados na mesma transação
        let renamed_brand = services
            .update_brand(
                &warehouse_a,
                &behringer.id,
                &eventrent_core::UpdateBrandInput {
                    name: "Behringer Pro Music".to_string(),
                    active: true,
                    expected_updated_at: behringer.updated_at.clone(),
                },
            )
            .await
            .unwrap();
        let search_by_new_brand = services
            .list_equipment_models(
                &tech_a,
                &CatalogListFilter {
                    query: Some("Pro Music".to_string()),
                    limit: 50,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(search_by_new_brand.total_count, 1);

        let renamed_cat = services
            .update_category(
                &warehouse_a,
                &mesas.category.id,
                &eventrent_core::UpdateCategoryInput {
                    parent_id: mesas.category.parent_id.clone(),
                    name: "Consoles Digitais".to_string(),
                    description: None,
                    sort_order: mesas.category.sort_order,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    expected_updated_at: mesas.category.updated_at.clone(),
                },
            )
            .await
            .unwrap();
        let _ = (renamed_brand, renamed_cat);
        let search_by_new_cat = services
            .list_equipment_models(
                &tech_a,
                &CatalogListFilter {
                    query: Some("Consoles Digitais".to_string()),
                    limit: 50,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(search_by_new_cat.total_count, 1);

        // 8.4 Item 0.4: Editar um modelo 50 vezes mantém a contagem de linhas em equipment_model_attribute_value constante
        let mut current_model = services
            .get_equipment_model(&warehouse_a, &created.model.id)
            .await
            .unwrap();
        for i in 1..=50 {
            current_model = services
                .update_equipment_model(
                    &warehouse_a,
                    &created.model.id,
                    &UpdateEquipmentModelInput {
                        category_id: mesas.category.id.clone(),
                        brand_id: Some(behringer.id.clone()),
                        name: "X32 Compact".to_string(),
                        model_code: Some("X32C".to_string()),
                        sku: Some("AUD-X32C".to_string()),
                        ean: Some("7891000315507".to_string()),
                        ncm: Some("85437099".to_string()),
                        description: Some(format!("Revisão {i}")),
                        control_mode: ControlMode::Serialized,
                        weight_kg: Some(15.4),
                        length_cm: Some(62.5),
                        width_cm: Some(50.6),
                        height_cm: Some(21.5),
                        power_watts: Some(120),
                        voltage: Some(VoltageOption::Bivolt),
                        amperage: Some(1.5),
                        requires_case: true,
                        units_per_case: Some(1),
                        daily_rate_cents: Some(35_000 + i),
                        replacement_value_cents: None,
                        cost_price_cents: None,
                        label_code: None,
                        label_pattern: None,
                        active: true,
                        attribute_values: vec![
                            AttributeValueInput {
                                definition_id: canais_def.definition.id.clone(),
                                value_text: None,
                                value_number: Some(32.0 + (i as f64)),
                                value_bool: None,
                            },
                            AttributeValueInput {
                                definition_id: proto_def.definition.id.clone(),
                                value_text: Some("Dante".to_string()),
                                value_number: None,
                                value_bool: None,
                            },
                        ],
                        expected_updated_at: current_model.model.updated_at.clone(),
                    },
                )
                .await
                .unwrap();
        }
        let total_attr_rows: i64 = sqlx::query(
            "SELECT COUNT(*) AS cnt FROM equipment_model_attribute_value WHERE tenant_id = ? AND model_id = ?",
        )
        .bind("tenant-cat-a")
        .bind(&created.model.id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .get("cnt");
        assert_eq!(
            total_attr_rows, 2,
            "50 edições devem manter exatamente 2 linhas físicas na tabela equipment_model_attribute_value"
        );

        // 8.5 Item 0.5: list_models com limit=0 usa padrão 50 (não 1), máximo 100 e escapa %, _ e \ com ESCAPE
        let second_model = services
            .create_equipment_model(
                &warehouse_a,
                &CreateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(behringer.id.clone()),
                    name: "Wing_Console 100%".to_string(),
                    model_code: Some("WING".to_string()),
                    sku: Some("AUD-WING".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: Some(50_000),
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();
        let _ = second_model;

        let default_limit_list = services
            .list_equipment_models(&tech_a, &CatalogListFilter::default())
            .await
            .unwrap();
        assert_eq!(
            default_limit_list.items.len(),
            2,
            "limit=0 deve usar padrão 50 e retornar os 2 modelos na primeira página"
        );
        assert!(default_limit_list.next_cursor.is_none());

        // Busca por '%' ou '_' literal só retorna quem realmente contém o caractere literal (e não curinga SQL)
        let wildcard_pct = services
            .list_equipment_models(
                &tech_a,
                &CatalogListFilter {
                    query: Some("100%".to_string()),
                    limit: 50,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(wildcard_pct.total_count, 1);
        assert_eq!(wildcard_pct.items[0].model.name, "Wing_Console 100%");

        let wildcard_underscore = services
            .list_equipment_models(
                &tech_a,
                &CatalogListFilter {
                    query: Some("Wing_Console".to_string()),
                    limit: 50,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(wildcard_underscore.total_count, 1);

        let only_pct = services
            .list_equipment_models(
                &tech_a,
                &CatalogListFilter {
                    query: Some("%%%".to_string()),
                    limit: 50,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(only_pct.total_count, 0);

        // 8.6 Item 0.6: Marca ou categoria inativa não pode ser atribuída a modelo novo nem ao trocar (modelo existente mantém)
        let inactive_brand = services
            .create_brand(
                &warehouse_a,
                &CreateBrandInput {
                    name: "Marca Inativa".to_string(),
                    active: false,
                },
            )
            .await
            .unwrap();
        let inactive_cat = services
            .create_category(
                &warehouse_a,
                &eventrent_core::CreateCategoryInput {
                    parent_id: None,
                    name: "Categoria Inativa".to_string(),
                    description: None,
                    sort_order: 99,
                    label_code: None,
                    label_pattern: None,
                    active: false,
                },
            )
            .await
            .unwrap();

        let new_with_inactive_brand = services
            .create_equipment_model(
                &warehouse_a,
                &CreateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(inactive_brand.id.clone()),
                    name: "Modelo Marca Inativa".to_string(),
                    model_code: None,
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await;
        assert!(matches!(
            new_with_inactive_brand,
            Err(CoreError::Validation(_))
        ));

        let new_with_inactive_cat = services
            .create_equipment_model(
                &warehouse_a,
                &CreateEquipmentModelInput {
                    category_id: inactive_cat.id.clone(),
                    brand_id: None,
                    name: "Modelo Cat Inativa".to_string(),
                    model_code: None,
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await;
        assert!(matches!(
            new_with_inactive_cat,
            Err(CoreError::Validation(_))
        ));

        let switch_to_inactive_brand = services
            .update_equipment_model(
                &warehouse_a,
                &created.model.id,
                &UpdateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(inactive_brand.id.clone()),
                    name: "X32 Compact".to_string(),
                    model_code: Some("X32C".to_string()),
                    sku: Some("AUD-X32C".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                    expected_updated_at: current_model.model.updated_at.clone(),
                },
            )
            .await;
        assert!(matches!(
            switch_to_inactive_brand,
            Err(CoreError::Validation(_))
        ));

        // 8.7 Item 0.8: Mensagens claras de duplicidade de SKU e (marca + código do modelo) com nome do modelo existente
        let dup_sku_err = services
            .create_equipment_model(
                &warehouse_a,
                &CreateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(behringer.id.clone()),
                    name: "Outro Console".to_string(),
                    model_code: Some("OUTRO-CODE".to_string()),
                    sku: Some("aud-x32c".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await;
        match dup_sku_err {
            Err(CoreError::Conflict(msg)) => {
                assert!(
                    msg.contains("X32 Compact"),
                    "Mensagem deve citar modelo que já usa o SKU: {msg}"
                );
            }
            other => panic!("Esperava Conflict de SKU duplicado, obteve {other:?}"),
        }

        let dup_brand_code_err = services
            .create_equipment_model(
                &warehouse_a,
                &CreateEquipmentModelInput {
                    category_id: mesas.category.id.clone(),
                    brand_id: Some(behringer.id.clone()),
                    name: "Outro Console 2".to_string(),
                    model_code: Some("x32c".to_string()),
                    sku: Some("AUD-NOVO-SKU".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await;
        match dup_brand_code_err {
            Err(CoreError::Conflict(msg)) => {
                assert!(
                    msg.contains("X32 Compact"),
                    "Mensagem deve citar modelo que já usa o código na marca: {msg}"
                );
            }
            other => panic!("Esperava Conflict de código duplicado na marca, obteve {other:?}"),
        }

        // 9. Isolamento multi-tenant + FK composta no banco
        let list_b = services
            .list_equipment_models(&warehouse_b, &CatalogListFilter::default())
            .await
            .unwrap();
        assert_eq!(list_b.total_count, 0);

        let cross_fk = sqlx::query(
            "INSERT INTO equipment_model (
                id, tenant_id, category_id, brand_id, name, name_sort,
                control_mode, requires_case, active, search_text, created_at, updated_at
             ) VALUES (?, ?, ?, NULL, 'Cross', 'cross', 'serialized', 0, 1, 'cross', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        )
        .bind("cross-model-1")
        .bind("tenant-cat-b")
        .bind(&mesas.category.id)
        .execute(&pool)
        .await;
        assert!(
            cross_fk.is_err(),
            "FK composta deve impedir vínculo cross-tenant"
        );
    }

    fn build_valid_test_webp(width: u32, height: u32, salt: u8) -> Vec<u8> {
        let mut chunks = Vec::new();
        chunks.extend_from_slice(b"WEBP");
        chunks.extend_from_slice(b"VP8X");
        chunks.extend_from_slice(&10u32.to_le_bytes());
        let w = width.saturating_sub(1);
        let h = height.saturating_sub(1);
        chunks.extend_from_slice(&[
            0x00,
            0,
            0,
            salt,
            (w & 0xFF) as u8,
            ((w >> 8) & 0xFF) as u8,
            ((w >> 16) & 0xFF) as u8,
            (h & 0xFF) as u8,
            ((h >> 8) & 0xFF) as u8,
            ((h >> 16) & 0xFF) as u8,
        ]);
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        out.extend_from_slice(&chunks);
        out
    }

    #[tokio::test]
    async fn test_store_media_fks_dedup_primary_rbac_quotas_audit_and_gc() {
        use eventrent_core::{
            AttachModelDocumentInput, AttachModelPhotoInput, CatalogListFilter, ControlMode,
            CoreServices, CreateCategoryInput, CreateEquipmentModelInput, InMemoryMediaStore,
            MediaDocType, MediaKind, MediaOrigin, MediaStore, ReorderModelMediaInput, SessionInfo,
            UpdateModelMediaInput, PERM_CATALOG_MANAGE, PERM_CATALOG_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone());
        let media_store = Arc::new(InMemoryMediaStore::new());
        let services = CoreServices::with_media_store(store.into_bundle(), media_store.clone());

        let now = Utc::now().to_rfc3339();
        for (tid, slug) in [("tenant-med-a", "med-a"), ("tenant-med-b", "med-b")] {
            sqlx::query(
                "INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(tid)
            .bind(tid)
            .bind(slug)
            .bind(slug)
            .bind(&now)
            .bind(&now)
            .execute(&pool)
            .await
            .unwrap();

            let role_id = format!("r-{tid}");
            sqlx::query(
                "INSERT INTO role (id, tenant_id, name, slug, is_system, created_at, updated_at)
                 VALUES (?, ?, 'Estoque', 'warehouse', 1, ?, ?)",
            )
            .bind(&role_id)
            .bind(tid)
            .bind(&now)
            .bind(&now)
            .execute(&pool)
            .await
            .unwrap();

            for role_slug in ["warehouse", "technician"] {
                let uid = format!("u-{tid}-{role_slug}");
                let email = format!("{uid}@eventrent.local");
                sqlx::query(
                    "INSERT INTO app_user (id, tenant_id, role_id, name, email, password_hash, active, created_at, updated_at)
                     VALUES (?, ?, ?, 'Operador', ?, 'hash', 1, ?, ?)",
                )
                .bind(&uid)
                .bind(tid)
                .bind(&role_id)
                .bind(&email)
                .bind(&now)
                .bind(&now)
                .execute(&pool)
                .await
                .unwrap();
            }
        }

        let make_session = |tenant_id: &str, role_slug: &str, perms: Vec<&str>| SessionInfo {
            user_id: format!("u-{tenant_id}-{role_slug}"),
            tenant_id: tenant_id.to_string(),
            name: "Operador Mídia".to_string(),
            email: "midia@eventrent.local".to_string(),
            role_id: format!("r-{role_slug}"),
            role_name: role_slug.to_string(),
            role_slug: role_slug.to_string(),
            permissions: perms.into_iter().map(|s| s.to_string()).collect(),
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 30,
            auth_epoch: 0,
        };

        let manager_a = make_session(
            "tenant-med-a",
            "warehouse",
            vec![PERM_CATALOG_READ, PERM_CATALOG_MANAGE],
        );
        let tech_a = make_session("tenant-med-a", "technician", vec![PERM_CATALOG_READ]);
        let manager_b = make_session(
            "tenant-med-b",
            "warehouse",
            vec![PERM_CATALOG_READ, PERM_CATALOG_MANAGE],
        );

        let cat_a = services
            .create_category(
                &manager_a,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "DJ".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                },
            )
            .await
            .unwrap();

        let model_1 = services
            .create_equipment_model(
                &manager_a,
                &CreateEquipmentModelInput {
                    category_id: cat_a.id.clone(),
                    brand_id: None,
                    name: "CDJ-3000".to_string(),
                    model_code: Some("CDJ-3000".to_string()),
                    sku: Some("DJ-CDJ-3000".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: Some(50000),
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        let model_2 = services
            .create_equipment_model(
                &manager_a,
                &CreateEquipmentModelInput {
                    category_id: cat_a.id.clone(),
                    brand_id: None,
                    name: "DJM-A9".to_string(),
                    model_code: Some("DJM-A9".to_string()),
                    sku: Some("DJ-DJM-A9".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: Some(45000),
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        // 1. Primeira foto anexada vira automaticamente principal (is_primary = true)
        let display_1 = build_valid_test_webp(1280, 720, 1);
        let thumb_1 = build_valid_test_webp(256, 144, 1);
        let photo_1 = services
            .attach_model_photo(
                &manager_a,
                &AttachModelPhotoInput {
                    model_id: model_1.model.id.clone(),
                    title: "Painel Frontal CDJ".to_string(),
                    origin: MediaOrigin::Manufacturer,
                    credit_note: Some("Pioneer DJ".to_string()),
                    original_filename: "cdj-frontal.webp".to_string(),
                    display_mime_type: "image/webp".to_string(),
                    display_bytes: display_1.clone(),
                    thumb_mime_type: "image/webp".to_string(),
                    thumb_bytes: thumb_1.clone(),
                },
            )
            .await
            .unwrap();
        assert!(photo_1.is_primary);
        assert_eq!(photo_1.sort_order, 0);

        // Lista de modelos agora traz primary_thumb_blob_id
        let listed = services
            .list_equipment_models(&tech_a, &CatalogListFilter::default())
            .await
            .unwrap();
        let listed_m1 = listed
            .items
            .iter()
            .find(|i| i.model.id == model_1.model.id)
            .unwrap();
        assert_eq!(listed_m1.primary_thumb_blob_id, photo_1.thumb_blob_id);

        // 2. Deduplicação por SHA-256 no mesmo tenant: anexar os mesmos bytes ao model_2 reutiliza blob_id
        let photo_m2 = services
            .attach_model_photo(
                &manager_a,
                &AttachModelPhotoInput {
                    model_id: model_2.model.id.clone(),
                    title: "Foto Compartilhada".to_string(),
                    origin: MediaOrigin::Own,
                    credit_note: None,
                    original_filename: "compartilhada.webp".to_string(),
                    display_mime_type: "image/webp".to_string(),
                    display_bytes: display_1.clone(),
                    thumb_mime_type: "image/webp".to_string(),
                    thumb_bytes: thumb_1.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            photo_1.blob_id, photo_m2.blob_id,
            "Deduplicação CAS por SHA-256 deve reutilizar o mesmo media_blob"
        );
        assert_eq!(photo_1.thumb_blob_id, photo_m2.thumb_blob_id);

        // 3. Segunda foto no model_1 entra como não-principal; definir principal e reordenar
        let display_2 = build_valid_test_webp(1024, 768, 2);
        let thumb_2 = build_valid_test_webp(256, 192, 2);
        let photo_2 = services
            .attach_model_photo(
                &manager_a,
                &AttachModelPhotoInput {
                    model_id: model_1.model.id.clone(),
                    title: "Painel Traseiro CDJ".to_string(),
                    origin: MediaOrigin::Own,
                    credit_note: None,
                    original_filename: "cdj-traseiro.webp".to_string(),
                    display_mime_type: "image/webp".to_string(),
                    display_bytes: display_2.clone(),
                    thumb_mime_type: "image/webp".to_string(),
                    thumb_bytes: thumb_2.clone(),
                },
            )
            .await
            .unwrap();
        assert!(!photo_2.is_primary);

        let promoted = services
            .set_primary_model_photo(&manager_a, &photo_2.id)
            .await
            .unwrap();
        assert!(promoted.is_primary);

        let reordered = services
            .reorder_model_media(
                &manager_a,
                &ReorderModelMediaInput {
                    model_id: model_1.model.id.clone(),
                    kind: MediaKind::Image,
                    ordered_link_ids: vec![photo_2.id.clone(), photo_1.id.clone()],
                },
            )
            .await
            .unwrap();
        assert_eq!(reordered[0].id, photo_2.id);
        assert!(reordered[0].is_primary);
        assert!(!reordered[1].is_primary);

        // 4. Concorrência otimista ao editar metadados de mídia
        let updated_meta = services
            .update_model_media_metadata(
                &manager_a,
                &UpdateModelMediaInput {
                    media_link_id: photo_2.id.clone(),
                    title: "Conexões Traseiras XLR/RCA".to_string(),
                    doc_type: None,
                    origin: MediaOrigin::Website,
                    credit_note: Some("Site Oficial".to_string()),
                    language: None,
                    version_note: None,
                    expected_updated_at: reordered[0].updated_at.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(updated_meta.title, "Conexões Traseiras XLR/RCA");
        assert_eq!(updated_meta.origin, MediaOrigin::Website);

        // Tentativa com timestamp antigo deve falhar com Conflict
        assert!(matches!(
            services
                .update_model_media_metadata(
                    &manager_a,
                    &UpdateModelMediaInput {
                        media_link_id: photo_2.id.clone(),
                        title: "Conflito".to_string(),
                        doc_type: None,
                        origin: MediaOrigin::Other,
                        credit_note: None,
                        language: None,
                        version_note: None,
                        expected_updated_at: "2020-01-01T00:00:00Z".to_string(),
                    },
                )
                .await,
            Err(CoreError::Conflict(_))
        ));

        // 5. RBAC: Técnico (somente catalog:read) pode listar e ler bytes, mas não pode enviar/editar/remover
        let tech_list = services
            .list_model_media(&tech_a, &model_1.model.id)
            .await
            .unwrap();
        assert_eq!(tech_list.len(), 2);
        let (_blob_meta, read_bytes) = services
            .get_media_blob_bytes(&tech_a, &photo_1.blob_id)
            .await
            .unwrap();
        assert_eq!(read_bytes, display_1);

        assert!(matches!(
            services.remove_model_media(&tech_a, &photo_1.id).await,
            Err(CoreError::Forbidden(_))
        ));
        assert!(matches!(
            services.collect_unreferenced_media(&tech_a).await,
            Err(CoreError::Forbidden(_))
        ));

        // 6. Isolamento entre tenants e FKs compostas / índices parciais no banco
        assert!(matches!(
            services
                .get_media_blob_bytes(&manager_b, &photo_1.blob_id)
                .await,
            Err(CoreError::NotFound(_))
        ));

        // Tentar inserir segundo principal direto no SQLite deve violar idx_equipment_model_media_one_primary_per_model
        let dup_primary_sql = sqlx::query(
            "UPDATE equipment_model_media SET is_primary = 1 WHERE tenant_id = ? AND id = ?",
        )
        .bind("tenant-med-a")
        .bind(&photo_1.id)
        .execute(&pool)
        .await;
        assert!(
            dup_primary_sql.is_err(),
            "Índice único parcial deve proibir duas fotos principais ativas no mesmo modelo"
        );

        // Tentar inserir vínculo cross-tenant em equipment_model_media deve violar FK composta
        let cross_tenant_media_fk = sqlx::query(
            "INSERT INTO equipment_model_media (
                id, tenant_id, model_id, asset_id, is_primary, sort_order, created_at, updated_at
             ) VALUES ('cross-emm', 'tenant-med-b', ?, ?, 0, 0, ?, ?)",
        )
        .bind(&model_1.model.id)
        .bind(&photo_1.asset_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            cross_tenant_media_fk.is_err(),
            "FK composta deve impedir vínculo de mídia entre tenants distintos"
        );

        // 7. Quotas: máximo 12 fotos e 20 documentos por modelo
        // model_1 já tem 2 fotos; adicionamos mais 10 (total 12) e a 13ª deve falhar
        for i in 3..=12 {
            let disp = build_valid_test_webp(640, 480, i as u8);
            let th = build_valid_test_webp(128, 96, i as u8);
            services
                .attach_model_photo(
                    &manager_a,
                    &AttachModelPhotoInput {
                        model_id: model_1.model.id.clone(),
                        title: format!("Foto {i}"),
                        origin: MediaOrigin::Own,
                        credit_note: None,
                        original_filename: format!("foto-{i}.webp"),
                        display_mime_type: "image/webp".to_string(),
                        display_bytes: disp,
                        thumb_mime_type: "image/webp".to_string(),
                        thumb_bytes: th,
                    },
                )
                .await
                .unwrap();
        }
        assert!(matches!(
            services
                .attach_model_photo(
                    &manager_a,
                    &AttachModelPhotoInput {
                        model_id: model_1.model.id.clone(),
                        title: "Foto 13 Excedente".to_string(),
                        origin: MediaOrigin::Own,
                        credit_note: None,
                        original_filename: "foto-13.webp".to_string(),
                        display_mime_type: "image/webp".to_string(),
                        display_bytes: build_valid_test_webp(640, 480, 99),
                        thumb_mime_type: "image/webp".to_string(),
                        thumb_bytes: build_valid_test_webp(128, 96, 99),
                    },
                )
                .await,
            Err(CoreError::Validation(msg)) if msg.contains("12 fotos")
        ));

        for i in 1..=20 {
            let pdf_bytes = format!("%PDF-1.7\n% Documento {i}\n%%EOF").into_bytes();
            services
                .attach_model_document(
                    &manager_a,
                    &AttachModelDocumentInput {
                        model_id: model_1.model.id.clone(),
                        title: format!("Manual {i}"),
                        doc_type: MediaDocType::Manual,
                        origin: MediaOrigin::Manufacturer,
                        credit_note: None,
                        language: Some("pt-BR".to_string()),
                        version_note: Some(format!("v{i}.0")),
                        original_filename: format!("manual-{i}.pdf"),
                        mime_type: "application/pdf".to_string(),
                        bytes: pdf_bytes,
                    },
                )
                .await
                .unwrap();
        }
        assert!(matches!(
            services
                .attach_model_document(
                    &manager_a,
                    &AttachModelDocumentInput {
                        model_id: model_1.model.id.clone(),
                        title: "Documento 21 Excedente".to_string(),
                        doc_type: MediaDocType::Other,
                        origin: MediaOrigin::Other,
                        credit_note: None,
                        language: None,
                        version_note: None,
                        original_filename: "doc-21.pdf".to_string(),
                        mime_type: "application/pdf".to_string(),
                        bytes: b"%PDF-1.7\n% 21\n%%EOF".to_vec(),
                    },
                )
                .await,
            Err(CoreError::Validation(msg)) if msg.contains("20 documentos")
        ));

        // 8. Coleta de lixo (collect_unreferenced_media):
        // Remover photo_2 (que só está em model_1) NÃO apaga o arquivo físico imediatamente:
        let photo_2_sha = photo_2.blob_sha256.clone();
        services
            .remove_model_media(&manager_a, &photo_2.id)
            .await
            .unwrap();
        assert!(
            media_store
                .exists_blob("tenant-med-a", &photo_2_sha)
                .await
                .unwrap(),
            "Remover vínculo não deve apagar arquivo físico antes da coleta de lixo"
        );

        // Como photo_2 era a principal de model_1, a próxima foto (photo_1) foi promovida a principal!
        let after_remove = services
            .list_model_media(&manager_a, &model_1.model.id)
            .await
            .unwrap();
        assert_eq!(after_remove[0].id, photo_1.id);
        assert!(after_remove[0].is_primary);

        // Remover photo_1 de model_1 (mas os mesmos blobs SHA-256 ainda estão vinculados a model_2 via photo_m2!)
        let shared_sha = photo_1.blob_sha256.clone();
        services
            .remove_model_media(&manager_a, &photo_1.id)
            .await
            .unwrap();

        // R7.4 / R7.6: Executa GC imediatamente com blob recente (< 10 min):
        // Os ativos órfãos são limpos, mas o blob_2 foi criado há menos de 10 min,
        // então ele é PRESERVADO pelo GC do banco!
        let gc_recent = services
            .collect_unreferenced_media(&manager_a)
            .await
            .unwrap();
        assert_eq!(
            gc_recent.deleted_blobs, 0,
            "Blob recente (< 10 min) deve ser preservado pelo GC do banco"
        );
        assert!(
            media_store
                .exists_blob("tenant-med-a", &photo_2_sha)
                .await
                .unwrap(),
            "Blob recente deve ser preservado em disco"
        );

        // Agora envelhecemos artificialmente o blob photo_2 no banco para mais de 10 minutos (ex.: 20 min atrás)
        sqlx::query("UPDATE media_blob SET created_at = datetime('now', '-20 minutes') WHERE tenant_id = 'tenant-med-a' AND sha256 = ?")
            .bind(&photo_2_sha)
            .execute(&pool)
            .await
            .unwrap();

        // Executa coleta de lixo manual: photo_2_sha agora DEVE ser apagado, mas shared_sha DEVE permanecer!
        let gc_1 = services
            .collect_unreferenced_media(&manager_a)
            .await
            .unwrap();
        assert!(gc_1.deleted_blobs >= 1);
        assert!(
            !media_store
                .exists_blob("tenant-med-a", &photo_2_sha)
                .await
                .unwrap(),
            "Blob sem nenhum vínculo ativo e > 10 min deve ser apagado pela coleta de lixo"
        );
        assert!(
            media_store
                .exists_blob("tenant-med-a", &shared_sha)
                .await
                .unwrap(),
            "Blob compartilhado ainda referenciado por outro modelo NÃO pode ser apagado pela coleta de lixo"
        );

        // Agora removemos o vínculo restante em model_2, envelhecemos shared_sha no banco e rodamos o GC novamente:
        services
            .remove_model_media(&manager_a, &photo_m2.id)
            .await
            .unwrap();
        sqlx::query("UPDATE media_blob SET created_at = datetime('now', '-20 minutes') WHERE tenant_id = 'tenant-med-a' AND sha256 = ?")
            .bind(&shared_sha)
            .execute(&pool)
            .await
            .unwrap();

        let gc_2 = services
            .collect_unreferenced_media(&manager_a)
            .await
            .unwrap();
        assert_eq!(gc_2.deleted_assets, 1);
        assert!(
            !media_store
                .exists_blob("tenant-med-a", &shared_sha)
                .await
                .unwrap(),
            "Após remover o último vínculo e passar 10 min, a coleta de lixo deve apagar o arquivo físico"
        );

        // 9. Auditoria transacional sem conteúdo binário dos arquivos
        let audit_entries = services
            .stores
            .audit
            .list_by_tenant("tenant-med-a", 100)
            .await
            .unwrap();
        assert!(audit_entries
            .iter()
            .any(|a| a.action == "catalog.model.photo_attached"));
        assert!(audit_entries
            .iter()
            .any(|a| a.action == "catalog.model.document_attached"));
        assert!(audit_entries
            .iter()
            .any(|a| a.action == "catalog.media.garbage_collected"));
        for entry in &audit_entries {
            assert!(
                !entry.summary.contains("RIFF") && !entry.summary.contains("%PDF-"),
                "Trilha de auditoria nunca deve armazenar o conteúdo binário do arquivo"
            );
        }
    }

    #[tokio::test]
    async fn test_media_attach_rewrites_blob_if_missing_after_transaction() {
        use eventrent_core::{
            AttachModelPhotoInput, ControlMode, CoreServices, CreateCategoryInput,
            CreateEquipmentModelInput, InMemoryMediaStore, MediaOrigin, MediaStore, Result,
            SessionInfo, PERM_CATALOG_MANAGE,
        };
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct RaceMediaStore {
            inner: InMemoryMediaStore,
            first_check_simulated: AtomicBool,
            put_call_count: AtomicUsize,
        }

        #[async_trait::async_trait]
        impl MediaStore for RaceMediaStore {
            async fn put_blob(
                &self,
                tenant_id: &str,
                sha256: &str,
                bytes: &[u8],
            ) -> Result<String> {
                self.put_call_count.fetch_add(1, Ordering::SeqCst);
                self.inner.put_blob(tenant_id, sha256, bytes).await
            }
            async fn get_blob(&self, tenant_id: &str, sha256: &str) -> Result<Vec<u8>> {
                self.inner.get_blob(tenant_id, sha256).await
            }
            async fn delete_blob(&self, tenant_id: &str, sha256: &str) -> Result<()> {
                self.inner.delete_blob(tenant_id, sha256).await
            }
            async fn exists_blob(&self, tenant_id: &str, sha256: &str) -> Result<bool> {
                // R7.5: Na primeira checagem de existência pós-transação, simula que o arquivo sumiu (corrida com GC antigo)
                if !self.first_check_simulated.swap(true, Ordering::SeqCst) {
                    let _ = self.inner.delete_blob(tenant_id, sha256).await;
                    Ok(false)
                } else {
                    self.inner.exists_blob(tenant_id, sha256).await
                }
            }
        }

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone());
        let race_store = Arc::new(RaceMediaStore {
            inner: InMemoryMediaStore::new(),
            first_check_simulated: AtomicBool::new(false),
            put_call_count: AtomicUsize::new(0),
        });
        let services = CoreServices::with_media_store(store.into_bundle(), race_store.clone());

        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at) VALUES ('t-race', 't-race', 'Race', 'race', ?, ?)"
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO role (id, tenant_id, name, slug, is_system, created_at, updated_at)
             VALUES ('r-race', 't-race', 'Gerência', 'manager', 1, ?, ?)",
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, role_id, name, email, password_hash, active, created_at, updated_at)
             VALUES ('u-race', 't-race', 'r-race', 'Operador Race', 'race@eventrent.local', 'hash', 1, ?, ?)"
        )
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let session = SessionInfo {
            user_id: "u-race".to_string(),
            tenant_id: "t-race".to_string(),
            name: "Operador Race".to_string(),
            email: "race@eventrent.local".to_string(),
            role_id: "r-race".to_string(),
            role_name: "Manager".to_string(),
            role_slug: "manager".to_string(),
            permissions: vec![PERM_CATALOG_MANAGE.to_string()],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 30,
            auth_epoch: 0,
        };

        let cat = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Luzes".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                },
            )
            .await
            .unwrap();

        let model = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: cat.id,
                    brand_id: None,
                    name: "Spot LED".to_string(),
                    model_code: None,
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        let webp_display = build_valid_test_webp(800, 600, 42);
        let webp_thumb = build_valid_test_webp(200, 150, 42);

        // Ao anexar, o race_store simula que o arquivo sumiu na checagem pós-transação.
        // O serviço R7.5 detecta exists_blob == false e regrava a partir do buffer mantido em memória!
        let attached = services
            .attach_model_photo(
                &session,
                &AttachModelPhotoInput {
                    model_id: model.model.id,
                    title: "Spot Foto".to_string(),
                    origin: MediaOrigin::Manufacturer,
                    credit_note: None,
                    original_filename: "spot.webp".to_string(),
                    display_bytes: webp_display.clone(),
                    display_mime_type: "image/webp".to_string(),
                    thumb_bytes: webp_thumb.clone(),
                    thumb_mime_type: "image/webp".to_string(),
                },
            )
            .await
            .unwrap();

        assert_eq!(attached.title, "Spot Foto");
        // Inicial: 2 puts (display + thumb). Pós-transação: display missing detectado -> 1 put extra para regravação = 3 puts no total!
        assert_eq!(race_store.put_call_count.load(Ordering::SeqCst), 3);
        assert!(race_store
            .exists_blob("t-race", &attached.blob_sha256)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn test_auth_epoch_invalidation_and_dynamic_permissions() {
        use eventrent_core::{
            ensure_default_tenant, CreateUserInput, InitialSetupInput, LoginInput, LoginPolicy,
            OperationMode, ResetPasswordInput, UpdateUserInput,
        };

        let pool = init_memory_db().await.unwrap();
        let stores = SqliteStore::new(pool).into_bundle();
        let tenant_id = ensure_default_tenant(stores.tenants.as_ref(), stores.branding.as_ref())
            .await
            .unwrap();

        let services = CoreServices::new(stores);

        // 1. Setup inicial do Tenant e Proprietário
        let setup = services
            .complete_initial_setup(
                &tenant_id,
                &InitialSetupInput {
                    company_name: "Locadora Epoch".to_string(),
                    owner_name: "Proprietário Epoch".to_string(),
                    owner_email: "owner@epoch.local".to_string(),
                    owner_password: "SenhaForte123!".to_string(),
                    mode: OperationMode::Local,
                },
                30,
            )
            .await
            .unwrap();

        let owner_session = setup.session;

        // 2. Proprietário cria papel de Técnico com permissão "catalog:read"
        let tech_role = services
            .stores
            .roles
            .create(
                &Role {
                    id: "role-tech-test".to_string(),
                    tenant_id: tenant_id.clone(),
                    name: "Técnico Teste".to_string(),
                    slug: "tech_test".to_string(),
                    description: None,
                    is_system: false,
                    created_at: Utc::now().to_rfc3339(),
                    updated_at: Utc::now().to_rfc3339(),
                    deleted_at: None,
                    created_by: Some(owner_session.user_id.clone()),
                },
                &["catalog:read".to_string()],
            )
            .await
            .unwrap();

        // 3. Proprietário cria usuário Técnico
        let tech_user = services
            .create_user(
                &owner_session,
                &CreateUserInput {
                    name: "Carlos Técnico".to_string(),
                    email: "carlos@epoch.local".to_string(),
                    password: "SenhaTecnico123!".to_string(),
                    role_id: tech_role.id.clone(),
                },
            )
            .await
            .unwrap();

        assert_eq!(tech_user.auth_epoch, 0);

        // 4. Técnico realiza login -> gera sessão com auth_epoch = 0
        let tech_session_v1 = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: "carlos@epoch.local".to_string(),
                    password: "SenhaTecnico123!".to_string(),
                },
                &LoginPolicy::default(),
                30,
            )
            .await
            .unwrap();

        assert_eq!(tech_session_v1.auth_epoch, 0);
        assert!(tech_session_v1.has_permission("catalog:read"));
        assert!(!tech_session_v1.has_permission("catalog:manage"));

        // Revalidação dinâmica com auth_epoch idêntico deve passar
        let revalidated_v1 = services.revalidate_session(&tech_session_v1).await.unwrap();
        assert_eq!(revalidated_v1.auth_epoch, 0);

        // 5. CENÁRIO 1: Troca de senha incrementa auth_epoch e invalida sessão anterior imediatamente
        services
            .reset_user_password(
                &owner_session,
                &tech_user.id,
                &ResetPasswordInput {
                    new_password: "NovaSenhaSegura456!".to_string(),
                },
            )
            .await
            .unwrap();

        // A sessão antiga tech_session_v1 DEVE ser rejeitada imediatamente
        let err_v1 = services
            .revalidate_session(&tech_session_v1)
            .await
            .unwrap_err();
        assert!(matches!(err_v1, CoreError::Unauthorized(_)));

        // Login com nova senha obtém auth_epoch = 1
        let tech_session_v2 = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: "carlos@epoch.local".to_string(),
                    password: "NovaSenhaSegura456!".to_string(),
                },
                &LoginPolicy::default(),
                30,
            )
            .await
            .unwrap();

        assert_eq!(tech_session_v2.auth_epoch, 1);
        assert!(services.revalidate_session(&tech_session_v2).await.is_ok());

        // 6. CENÁRIO 2: Regeneração de chave de recuperação incrementa auth_epoch e invalida sessão anterior
        services
            .regenerate_recovery_key(
                &tech_session_v2,
                "NovaSenhaSegura456!",
                &LoginPolicy::default(),
            )
            .await
            .unwrap();

        // tech_session_v2 agora está revogada
        let err_v2 = services
            .revalidate_session(&tech_session_v2)
            .await
            .unwrap_err();
        assert!(matches!(err_v2, CoreError::Unauthorized(_)));

        // Novo login obtém auth_epoch = 2
        let tech_session_v3 = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: "carlos@epoch.local".to_string(),
                    password: "NovaSenhaSegura456!".to_string(),
                },
                &LoginPolicy::default(),
                30,
            )
            .await
            .unwrap();

        assert_eq!(tech_session_v3.auth_epoch, 2);

        // 7. CENÁRIO 3: Alteração de papel/permissões reflete dinamicamente
        let manager_role = services
            .stores
            .roles
            .create(
                &Role {
                    id: "role-mgr-test".to_string(),
                    tenant_id: tenant_id.clone(),
                    name: "Gerente Teste".to_string(),
                    slug: "mgr_test".to_string(),
                    description: None,
                    is_system: false,
                    created_at: Utc::now().to_rfc3339(),
                    updated_at: Utc::now().to_rfc3339(),
                    deleted_at: None,
                    created_by: Some(owner_session.user_id.clone()),
                },
                &["catalog:read".to_string(), "catalog:manage".to_string()],
            )
            .await
            .unwrap();

        services
            .update_user(
                &owner_session,
                &tech_user.id,
                &UpdateUserInput {
                    name: "Carlos Gerente".to_string(),
                    email: "carlos@epoch.local".to_string(),
                    role_id: manager_role.id.clone(),
                },
            )
            .await
            .unwrap();

        // Sessão anterior é invalidada porque o papel/dados do usuário mudaram (auth_epoch incrementou para 3)
        let err_v3 = services
            .revalidate_session(&tech_session_v3)
            .await
            .unwrap_err();
        assert!(matches!(err_v3, CoreError::Unauthorized(_)));

        // Novo login tem as permissões de gerente
        let tech_session_v4 = services
            .login(
                &tenant_id,
                &LoginInput {
                    email: "carlos@epoch.local".to_string(),
                    password: "NovaSenhaSegura456!".to_string(),
                },
                &LoginPolicy::default(),
                30,
            )
            .await
            .unwrap();

        assert_eq!(tech_session_v4.auth_epoch, 3);
        assert!(tech_session_v4.has_permission("catalog:manage"));

        // 8. CENÁRIO 4: Desativação do usuário rejeita a sessão imediatamente
        services
            .set_user_active(&owner_session, &tech_user.id, false)
            .await
            .unwrap();

        let err_v4 = services
            .revalidate_session(&tech_session_v4)
            .await
            .unwrap_err();
        assert!(matches!(err_v4, CoreError::Unauthorized(_)));
    }

    #[tokio::test]
    async fn test_migration_0011_schema_triggers_and_constraints() {
        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;

        // 1. Confere que a migração 0011 é puramente estrutural (não semeia warehouse nem patrimony_seq)
        let initial_wh_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM warehouse WHERE tenant_id = ?")
                .bind(&tenant_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            initial_wh_count, 0,
            "Migração 0011 deve ser puramente DDL sem seed"
        );

        let initial_seq_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM equipment_patrimony_seq WHERE tenant_id = ?")
                .bind(&tenant_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            initial_seq_count, 0,
            "Sequência de patrimônio não deve existir antes de uso"
        );

        // 2. ensure_default_inventory cria o depósito padrão idempotente
        let default_wh =
            eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
                .await
                .unwrap();
        assert_eq!(default_wh.name, "Depósito principal");
        assert_eq!(default_wh.code, "PRINCIPAL");
        assert!(default_wh.is_default);

        // Chamada idempotente retorna o mesmo depósito
        let default_wh_again =
            eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
                .await
                .unwrap();
        assert_eq!(default_wh.id, default_wh_again.id);

        // 3. Tentar inserir um segundo depósito padrão deve falhar pelo índice único parcial
        let second_default_err = sqlx::query(
            "INSERT INTO warehouse (id, tenant_id, name, code, is_default, active, created_at, updated_at)
             VALUES ('wh_second', ?, 'Segundo Depósito Padrão', 'SEC_DEF', 1, 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(&tenant_id)
        .execute(&pool)
        .await;
        assert!(
            second_default_err.is_err(),
            "Segundo depósito padrão ativo deve violar índice único parcial"
        );

        // 4. Criação de categoria e modelo para teste de movimentação e saldo
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
             VALUES ('cat_01', ?, 'Áudio', 'audio', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, created_at, updated_at)
             VALUES ('mod_01', ?, 'cat_01', 'Pioneer CDJ-3000', 'pioneer cdj-3000', 'pioneer cdj-3000', 'serialized', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 5. Teste da constraint de saldo não-negativo em stock_balance
        let negative_balance_err = sqlx::query(
            "INSERT INTO stock_balance (id, tenant_id, warehouse_id, equipment_model_id, quantity_on_hand, updated_at)
             VALUES ('sb_01', ?, (SELECT id FROM warehouse WHERE tenant_id = ? LIMIT 1), 'mod_01', -1, ?)",
        )
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            negative_balance_err.is_err(),
            "Saldo negativo deve ser categoricamente bloqueado por CHECK constraint"
        );

        // 6. Teste de triggers de imutabilidade append-only em stock_movement
        let role_id: String = sqlx::query_scalar("SELECT id FROM role WHERE tenant_id = ? LIMIT 1")
            .bind(&tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let user_id = "usr_test_operator";
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Operador', 'op@test.local', 'hash', ?, 1, ?, ?)",
        )
        .bind(user_id)
        .bind(&tenant_id)
        .bind(&role_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let wh_id: String =
            sqlx::query_scalar("SELECT id FROM warehouse WHERE tenant_id = ? LIMIT 1")
                .bind(&tenant_id)
                .fetch_one(&pool)
                .await
                .unwrap();

        sqlx::query(
            "INSERT INTO stock_movement (id, tenant_id, equipment_model_id, to_warehouse_id, movement_type, quantity, reason, performed_by_user_id, created_at)
             VALUES ('sm_01', ?, 'mod_01', ?, 'purchase_in', 5, 'Compra inicial', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&wh_id)
        .bind(user_id)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // UPDATE em stock_movement DEVE ser abortado pelo trigger
        let update_err = sqlx::query("UPDATE stock_movement SET quantity = 10 WHERE id = 'sm_01'")
            .execute(&pool)
            .await;
        assert!(
            update_err.is_err(),
            "UPDATE em stock_movement deve ser abortado pelo trigger trg_stock_movement_no_update"
        );

        // DELETE em stock_movement DEVE ser abortado pelo trigger
        let delete_err = sqlx::query("DELETE FROM stock_movement WHERE id = 'sm_01'")
            .execute(&pool)
            .await;
        assert!(
            delete_err.is_err(),
            "DELETE em stock_movement deve ser abortado pelo trigger trg_stock_movement_no_delete"
        );
    }

    #[tokio::test]
    async fn test_migration_0012_schema_triggers_and_constraints() {
        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;

        let now = Utc::now().to_rfc3339();

        // 1. patrimony_counter: inserção e atualização atômica de last_number
        sqlx::query(
            "INSERT INTO patrimony_counter (tenant_id, counter_key, last_number, updated_at)
             VALUES (?, 'ILU-2026', 10, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let updated_count: i64 = sqlx::query_scalar(
            "UPDATE patrimony_counter SET last_number = last_number + 5, updated_at = ?
             WHERE tenant_id = ? AND counter_key = 'ILU-2026'
             RETURNING last_number",
        )
        .bind(&now)
        .bind(&tenant_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(updated_count, 15);

        // 2. Colunas novas em equipment_category e equipment_model
        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, label_code, label_pattern, created_at, updated_at)
             VALUES ('cat_012', ?, 'Iluminação', 'iluminacao', 'ILU', '{CAT}-{SEQ:4}', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, label_code, label_pattern, created_at, updated_at)
             VALUES ('mod_012', ?, 'cat_012', 'Moving Beam 230', 'moving beam 230', 'moving beam 230', 'serialized', 'BM230', '{CAT}-{MODELO}-{SEQ:4}', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let role_id: String = sqlx::query_scalar("SELECT id FROM role WHERE tenant_id = ? LIMIT 1")
            .bind(&tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let user_id = "usr_012_test";
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Gestor', 'gestor@012.local', 'hash', ?, 1, ?, ?)",
        )
        .bind(user_id)
        .bind(&tenant_id)
        .bind(&role_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 3. unit_batch
        sqlx::query(
            "INSERT INTO unit_batch (id, tenant_id, request_id, equipment_model_id, total_cost_cents, quantity, prefix_applied, created_at, created_by)
             VALUES ('batch_01', ?, 'req_mig_01', 'mod_012', 100000, 10, 'ILU-', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(user_id)
        .execute(&pool)
        .await
        .unwrap();

        // Quantidade <= 0 deve falhar
        let batch_zero_err = sqlx::query(
            "INSERT INTO unit_batch (id, tenant_id, request_id, equipment_model_id, quantity, prefix_applied, created_at, created_by)
             VALUES ('batch_02', ?, 'req_mig_02', 'mod_012', 0, 'ILU-', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(user_id)
        .execute(&pool)
        .await;
        assert!(batch_zero_err.is_err());

        // Quantidade > 500 deve falhar pelo CHECK (1..=500)
        let batch_over_err = sqlx::query(
            "INSERT INTO unit_batch (id, tenant_id, request_id, equipment_model_id, quantity, prefix_applied, created_at, created_by)
             VALUES ('batch_03', ?, 'req_mig_03', 'mod_012', 501, 'ILU-', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(user_id)
        .execute(&pool)
        .await;
        assert!(batch_over_err.is_err());

        // label_code inválido (minúsculas ou > 8 chars) deve falhar pelo CHECK
        let bad_cat_code = sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, label_code, created_at, updated_at)
             VALUES ('cat_bad', ?, 'Invalida', 'invalida', 'ilu-bad!', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(bad_cat_code.is_err());

        // 4. equipment_container e depósito padrão
        let wh = eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        sqlx::query(
            "INSERT INTO equipment_container (id, tenant_id, code, name, container_type, capacity, current_warehouse_id, created_at, updated_at)
             VALUES ('cont_01', ?, 'CASE-BM-01', 'Case Duplo Beam #01', 'flight_case', 2, ?, ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&wh.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // Código duplicado no mesmo tenant deve falhar
        let cont_dup_err = sqlx::query(
            "INSERT INTO equipment_container (id, tenant_id, code, name, container_type, capacity, current_warehouse_id, created_at, updated_at)
             VALUES ('cont_02', ?, 'CASE-BM-01', 'Case Duplo Beam #02', 'flight_case', 2, ?, ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&wh.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(cont_dup_err.is_err());

        // 5. equipment_unit com batch_id e container_id
        sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, batch_id, container_id, created_at, updated_at)
             VALUES ('unit_012_1', ?, 'mod_012', ?, 'ILU-BM230-0001', 'batch_01', 'cont_01', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&wh.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 6. label_template
        sqlx::query(
            "INSERT INTO label_template (id, tenant_id, name, media_type, width_mm, height_mm, is_default, created_at, updated_at)
             VALUES ('tpl_01', ?, 'Zebra 100x50', 'roll', 100.0, 50.0, 1, ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 7. label_print_log e triggers de imutabilidade
        sqlx::query(
            "INSERT INTO label_print_log (id, tenant_id, template_id, unit_ids_json, total_printed, printed_by, printed_at)
             VALUES ('log_01', ?, 'tpl_01', '[\"unit_012_1\"]', 1, ?, ?)",
        )
        .bind(&tenant_id)
        .bind(user_id)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // UPDATE em label_print_log deve falhar
        let update_log_err =
            sqlx::query("UPDATE label_print_log SET total_printed = 2 WHERE id = 'log_01'")
                .execute(&pool)
                .await;
        assert!(
            update_log_err.is_err(),
            "UPDATE em label_print_log deve ser abortado pelo trigger trg_label_print_log_no_update"
        );

        // DELETE em label_print_log deve falhar
        let delete_log_err = sqlx::query("DELETE FROM label_print_log WHERE id = 'log_01'")
            .execute(&pool)
            .await;
        assert!(
            delete_log_err.is_err(),
            "DELETE em label_print_log deve ser abortado pelo trigger trg_label_print_log_no_delete"
        );
    }

    #[tokio::test]
    async fn test_store_inventory_operations_crud_ledger() {
        use eventrent_core::{
            CoreServices, EquipmentUnit, PhysicalCondition, SessionInfo, StockMovement,
            StockMovementType, UnitOrigin, UnitStatus, Warehouse,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        let now = Utc::now().to_rfc3339();

        // Provisiona usuário operador e media_blob para integridade referencial
        let role_id: String = sqlx::query_scalar("SELECT id FROM role WHERE tenant_id = ? LIMIT 1")
            .bind(&tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let user_id = "usr_test_operator";
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Operador', 'op@test.local', 'hash', ?, 1, ?, ?)",
        )
        .bind(user_id)
        .bind(&tenant_id)
        .bind(&role_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO media_blob (id, tenant_id, sha256, mime_type, byte_size, storage_key, created_at, updated_at)
             VALUES ('blob_test_001', ?, 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855', 'image/jpeg', 1024, 'media/test/e3/e3b0.jpg', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 1. Depósitos: buscar default existente
        let default_wh = store
            .inventory
            .get_default_warehouse(&tenant_id)
            .await
            .unwrap()
            .expect("Depósito padrão deve existir");
        assert_eq!(default_wh.name, "Depósito principal");
        assert!(default_wh.is_default);

        // Criar segundo depósito
        let wh2_id = Uuid::now_v7().to_string();
        let wh2 = Warehouse {
            id: wh2_id.clone(),
            tenant_id: tenant_id.clone(),
            name: "Depósito Secundário".to_string(),
            code: "DEP-02".to_string(),
            description: None,
            address_line1: None,
            address_line2: None,
            city: None,
            state: None,
            postal_code: None,
            is_default: false,
            active: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: Some(user_id.to_string()),
        };
        store.inventory.create_warehouse(&wh2).await.unwrap();

        // Listar depósitos (devem ser 2)
        let warehouses = store
            .inventory
            .list_warehouses(&tenant_id, false)
            .await
            .unwrap();
        assert_eq!(warehouses.len(), 2);

        // Trocar default para o depósito 2
        store
            .inventory
            .set_default_warehouse(&tenant_id, &wh2_id)
            .await
            .unwrap();
        let new_default = store
            .inventory
            .get_default_warehouse(&tenant_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(new_default.id, wh2_id);

        let old_default = store
            .inventory
            .find_warehouse_by_id(&tenant_id, &default_wh.id)
            .await
            .unwrap()
            .unwrap();
        assert!(!old_default.is_default);

        // 2. Sequência de Patrimônio Atômica
        let tag1 = store
            .inventory
            .next_patrimony_tag(&tenant_id)
            .await
            .unwrap();
        let tag2 = store
            .inventory
            .next_patrimony_tag(&tenant_id)
            .await
            .unwrap();
        assert_eq!(tag1, "EQ000001");
        assert_eq!(tag2, "EQ000002");

        // 3. Cadastrar Categoria e Modelo
        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
             VALUES ('cat_test_inv', ?, 'Iluminação', 'iluminacao', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let model_id = "mod_moving_head";
        sqlx::query(
            "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, cost_price_cents, replacement_value_cents, created_at, updated_at)
             VALUES (?, ?, 'cat_test_inv', 'Moving Head 7R', 'moving head 7r', 'moving head 7r', 'serialized', 250000, 450000, ?, ?)",
        )
        .bind(model_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 4. Cadastrar Unidade Física Serializada
        let unit1_id = Uuid::now_v7().to_string();
        let unit1 = EquipmentUnit {
            id: unit1_id.clone(),
            tenant_id: tenant_id.clone(),
            equipment_model_id: model_id.to_string(),
            warehouse_id: default_wh.id.clone(),
            patrimony_tag: tag1.clone(),
            serial_number: Some("SN-7R-9988".to_string()),
            status: UnitStatus::Available,
            physical_condition: PhysicalCondition::New,
            notes: Some("Em perfeito estado".to_string()),
            acquisition_date: Some("2026-01-15".to_string()),
            warranty_expires_at: None,
            acquisition_cost_cents: Some(150000),
            supplier_id: None,
            invoice_number: Some("NF-12345".to_string()),
            origin: UnitOrigin::Own,
            return_by: None,
            usage_hours: 0,
            location_note: Some("Prateleira A1".to_string()),
            batch_id: None,
            container_id: None,
            active: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
            created_by: Some(user_id.to_string()),
        };
        store.inventory.create_unit(&unit1).await.unwrap();

        // Buscar por patrimônio e ID
        let found_by_tag = store
            .inventory
            .find_unit_by_patrimony(&tenant_id, &tag1)
            .await
            .unwrap();
        assert!(found_by_tag.is_some());
        assert_eq!(
            found_by_tag.unwrap().serial_number.as_deref(),
            Some("SN-7R-9988")
        );

        // Atualizar condição física e notas
        let mut unit1_mut = unit1.clone();
        unit1_mut.physical_condition = PhysicalCondition::Good;
        unit1_mut.notes = Some("Revisado".to_string());
        store.inventory.update_unit(&unit1_mut).await.unwrap();

        // 5. Livro-Razão e Movimentações de Estoque
        let mov1 = StockMovement {
            id: Uuid::now_v7().to_string(),
            tenant_id: tenant_id.clone(),
            equipment_model_id: model_id.to_string(),
            equipment_unit_id: Some(unit1_id.clone()),
            from_warehouse_id: None,
            to_warehouse_id: Some(default_wh.id.clone()),
            movement_type: StockMovementType::PurchaseIn,
            quantity: 10,
            previous_unit_status: None,
            new_unit_status: None,
            reason: "Entrada por NF 1234".to_string(),
            reference_id: None,
            performed_by_user_id: user_id.to_string(),
            created_at: now.clone(),
        };
        store.inventory.record_stock_movement(&mov1).await.unwrap();

        let bal1 = store
            .inventory
            .get_stock_balance(&tenant_id, &default_wh.id, model_id)
            .await
            .unwrap()
            .expect("Saldo deve existir");
        assert_eq!(bal1.quantity_on_hand, 10);

        // Transferência de 3 itens de default_wh para wh2
        let mov2 = StockMovement {
            id: Uuid::now_v7().to_string(),
            tenant_id: tenant_id.clone(),
            equipment_model_id: model_id.to_string(),
            equipment_unit_id: None,
            from_warehouse_id: Some(default_wh.id.clone()),
            to_warehouse_id: Some(wh2_id.clone()),
            movement_type: StockMovementType::TransferOut,
            quantity: 3,
            previous_unit_status: None,
            new_unit_status: None,
            reason: "Transferência para filial".to_string(),
            reference_id: None,
            performed_by_user_id: user_id.to_string(),
            created_at: now.clone(),
        };
        store.inventory.record_stock_movement(&mov2).await.unwrap();

        let bal1_after = store
            .inventory
            .get_stock_balance(&tenant_id, &default_wh.id, model_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bal1_after.quantity_on_hand, 7);

        let bal2 = store
            .inventory
            .get_stock_balance(&tenant_id, &wh2_id, model_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bal2.quantity_on_hand, 3);

        // 7. Teste de Mascaramento Financeiro via CoreServices
        let services = CoreServices::new(store);

        // Criar usuário sem permissão finance:read (ex: Operador Técnico)
        let tech_session = SessionInfo {
            user_id: "usr_tech".to_string(),
            tenant_id: tenant_id.clone(),
            name: "Técnico".to_string(),
            email: "tech@local.test".to_string(),
            role_id: "role_tech".to_string(),
            role_name: "Técnico".to_string(),
            role_slug: "tecnico".to_string(),
            permissions: vec!["catalog:read".to_string(), "inventory:read".to_string()],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let model_tech = services
            .get_equipment_model(&tech_session, model_id)
            .await
            .unwrap();
        assert_eq!(
            model_tech.model.cost_price_cents, None,
            "Sem finance:read, cost_price_cents deve ser mascarado"
        );
        assert_eq!(
            model_tech.model.replacement_value_cents, None,
            "Sem finance:read, replacement_value_cents deve ser mascarado"
        );

        // Criar usuário com finance:read (ex: Proprietário/Financeiro)
        let finance_session = SessionInfo {
            user_id: "usr_fin".to_string(),
            tenant_id: tenant_id.clone(),
            name: "Financeiro".to_string(),
            email: "fin@local.test".to_string(),
            role_id: "role_fin".to_string(),
            role_name: "Financeiro".to_string(),
            role_slug: "financeiro".to_string(),
            permissions: vec![
                "catalog:read".to_string(),
                "inventory:read".to_string(),
                "finance:read".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let model_fin = services
            .get_equipment_model(&finance_session, model_id)
            .await
            .unwrap();
        assert_eq!(
            model_fin.model.cost_price_cents,
            Some(250000),
            "Com finance:read, cost_price_cents deve ser exibido"
        );
        assert_eq!(
            model_fin.model.replacement_value_cents,
            Some(450000),
            "Com finance:read, replacement_value_cents deve ser exibido"
        );
    }

    #[tokio::test]
    async fn test_inventory_patrimony_concurrency_no_duplicates_or_gaps() {
        let pool = init_memory_db().await.unwrap();
        let store = std::sync::Arc::new(SqliteStore::new(pool).into_bundle());
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();

        // Dispara 12 tarefas simultâneas (>= 8 tarefas exigidas por R3a)
        const CONCURRENT_TASKS: usize = 12;
        let mut handles = Vec::with_capacity(CONCURRENT_TASKS);

        for _ in 0..CONCURRENT_TASKS {
            let store_clone = store.clone();
            let tenant_id_clone = tenant_id.clone();
            handles.push(tokio::spawn(async move {
                store_clone
                    .inventory
                    .next_patrimony_tag(&tenant_id_clone)
                    .await
            }));
        }

        let mut tags = Vec::with_capacity(CONCURRENT_TASKS);
        for handle in handles {
            let res = handle.await.unwrap();
            assert!(
                res.is_ok(),
                "Geração concorrente de patrimônio não deve falhar: {:?}",
                res.err()
            );
            tags.push(res.unwrap());
        }

        // 1. Confere unicidade absoluta (sem duplicatas)
        let unique_set: std::collections::HashSet<_> = tags.iter().cloned().collect();
        assert_eq!(
            unique_set.len(),
            CONCURRENT_TASKS,
            "Todas as tags de patrimônio geradas concorrentemente devem ser únicas"
        );

        // 2. Confere ausência de lacunas (gaps)
        let mut numbers: Vec<i64> = tags
            .iter()
            .map(|t| {
                eventrent_core::parse_patrimony_number(t).expect("Tag deve ser formato EQxxxxxx")
            })
            .collect();
        numbers.sort();

        let expected_numbers: Vec<i64> = (1..=(CONCURRENT_TASKS as i64)).collect();
        assert_eq!(
            numbers, expected_numbers,
            "Sequência atômica sob concorrência não pode apresentar lacunas nem saltos"
        );
    }

    #[tokio::test]
    async fn test_inventory_stock_movement_concurrency_ledger_sum_and_no_negative() {
        use eventrent_core::{
            CoreServices, RecordStockMovementInput, SessionInfo, StockMovementFilter,
            StockMovementType,
        };

        let pool = init_memory_db().await.unwrap();
        let stores = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(stores.tenants.as_ref(), stores.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&stores, &tenant_id).await;

        let default_wh =
            eventrent_core::ensure_default_inventory(&tenant_id, stores.inventory.as_ref())
                .await
                .unwrap();

        let now = Utc::now().to_rfc3339();
        let user_id = "usr_stock_op";
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Estoquista', 'est@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'warehouse'), 1, ?, ?)",
        )
        .bind(user_id)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let session = SessionInfo {
            user_id: user_id.to_string(),
            tenant_id: tenant_id.clone(),
            name: "Estoquista".to_string(),
            email: "est@local.test".to_string(),
            role_id: "role_est".to_string(),
            role_name: "Estoque".to_string(),
            role_slug: "estoque".to_string(),
            permissions: vec![
                "catalog:read".to_string(),
                "warehouse:read".to_string(),
                "warehouse:operate".to_string(),
                "inventory:read".to_string(),
                "inventory:manage".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let services = std::sync::Arc::new(CoreServices::new(stores));

        // Cadastra categoria e modelo com controle por quantidade
        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
             VALUES ('cat_cabos', ?, 'Cabos', 'cabos', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let model_id = "mod_cabo_xlr_10m";
        sqlx::query(
            "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, created_at, updated_at)
             VALUES (?, ?, 'cat_cabos', 'Cabo XLR 10m', 'cabo xlr 10m', 'cabo xlr 10m', 'quantity', ?, ?)",
        )
        .bind(model_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 1. Entrada de 10 unidades
        services
            .record_stock_movement(
                &session,
                &RecordStockMovementInput {
                    equipment_model_id: model_id.to_string(),
                    from_warehouse_id: None,
                    to_warehouse_id: Some(default_wh.id.clone()),
                    movement_type: StockMovementType::PurchaseIn,
                    quantity: 10,
                    reason: "Compra de lote inicial de cabos".to_string(),
                    reference_id: None,
                },
            )
            .await
            .unwrap();

        // 2. Retirada de 9 unidades, restando exatamente 1 unidade no depósito
        services
            .record_stock_movement(
                &session,
                &RecordStockMovementInput {
                    equipment_model_id: model_id.to_string(),
                    from_warehouse_id: Some(default_wh.id.clone()),
                    to_warehouse_id: None,
                    movement_type: StockMovementType::LossOut,
                    quantity: 9,
                    reason: "Baixa de 9 cabos para descarte".to_string(),
                    reference_id: None,
                },
            )
            .await
            .unwrap();

        let bal_before = services
            .get_stock_balance(&session, &default_wh.id, model_id)
            .await
            .unwrap();
        assert_eq!(
            bal_before.quantity_on_hand, 1,
            "Deve restar exatamente 1 item"
        );

        // 3. Concorrência Crítica: 2 saídas simultâneas disputando o ÚLTIMO item
        let (task1, task2) = tokio::join!(
            {
                let s = services.clone();
                let sess = session.clone();
                let wh = default_wh.id.clone();
                async move {
                    s.record_stock_movement(
                        &sess,
                        &RecordStockMovementInput {
                            equipment_model_id: model_id.to_string(),
                            from_warehouse_id: Some(wh),
                            to_warehouse_id: None,
                            movement_type: StockMovementType::LossOut,
                            quantity: 1,
                            reason: "Saída Concorrente 1 do último item".to_string(),
                            reference_id: None,
                        },
                    )
                    .await
                }
            },
            {
                let s = services.clone();
                let sess = session.clone();
                let wh = default_wh.id.clone();
                async move {
                    s.record_stock_movement(
                        &sess,
                        &RecordStockMovementInput {
                            equipment_model_id: model_id.to_string(),
                            from_warehouse_id: Some(wh),
                            to_warehouse_id: None,
                            movement_type: StockMovementType::LossOut,
                            quantity: 1,
                            reason: "Saída Concorrente 2 do último item".to_string(),
                            reference_id: None,
                        },
                    )
                    .await
                }
            }
        );

        // Exatamente UMA operação deve vencer e a outra DEVE falhar
        let outcomes = [task1.is_ok(), task2.is_ok()];
        let successes = outcomes.iter().filter(|&&ok| ok).count();
        let failures = outcomes.iter().filter(|&&ok| !ok).count();
        assert_eq!(
            successes, 1,
            "Exatamente uma das saídas simultâneas deve ter sucesso"
        );
        assert_eq!(
            failures, 1,
            "Exatamente uma das saídas simultâneas deve falhar por falta de saldo"
        );

        // 4. Saldo em mãos NUNCA fica negativo (deve ser exatamente 0)
        let bal_after = services
            .get_stock_balance(&session, &default_wh.id, model_id)
            .await
            .unwrap();
        assert_eq!(
            bal_after.quantity_on_hand, 0,
            "Saldo final deve ser exatamente 0 (nunca negativo)"
        );

        // 5. Conciliação com o livro-razão (soma dos movimentos = saldo)
        let movements = services
            .list_stock_movements(
                &session,
                &StockMovementFilter {
                    equipment_model_id: Some(model_id.to_string()),
                    warehouse_id: Some(default_wh.id.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let mut computed_balance: i64 = 0;
        for m in &movements {
            if m.to_warehouse_id.as_deref() == Some(&default_wh.id) {
                computed_balance += m.quantity;
            }
            if m.from_warehouse_id.as_deref() == Some(&default_wh.id) {
                computed_balance -= m.quantity;
            }
        }
        assert_eq!(
            computed_balance, bal_after.quantity_on_hand,
            "A soma algébrica do livro-razão deve ser identicamente igual ao saldo em mãos"
        );
    }

    #[tokio::test]
    async fn test_inventory_triggers_append_only_explicit_update_delete() {
        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let default_wh =
            eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
                .await
                .unwrap();

        let now = Utc::now().to_rfc3339();
        let role_id: String = sqlx::query_scalar("SELECT id FROM role WHERE tenant_id = ? LIMIT 1")
            .bind(&tenant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let user_id = "usr_append_only_op";
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Op Append Only', 'append@local.test', 'hash', ?, 1, ?, ?)",
        )
        .bind(user_id)
        .bind(&tenant_id)
        .bind(&role_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
             VALUES ('cat_ao', ?, 'Vídeo', 'video', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, created_at, updated_at)
             VALUES ('mod_ao', ?, 'cat_ao', 'Painel LED P3', 'painel led p3', 'painel led p3', 'quantity', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let mov_id = "mov_immutable_001";
        sqlx::query(
            "INSERT INTO stock_movement (id, tenant_id, equipment_model_id, to_warehouse_id, movement_type, quantity, reason, performed_by_user_id, created_at)
             VALUES (?, ?, 'mod_ao', ?, 'purchase_in', 50, 'Lote inicial painéis', ?, ?)",
        )
        .bind(mov_id)
        .bind(&tenant_id)
        .bind(&default_wh.id)
        .bind(user_id)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // Tentativa explícita de UPDATE: deve falhar com RAISE(ABORT)
        let update_res = sqlx::query("UPDATE stock_movement SET quantity = 100 WHERE id = ?")
            .bind(mov_id)
            .execute(&pool)
            .await;
        assert!(
            update_res.is_err(),
            "UPDATE em stock_movement deve ser abortado pelo trigger trg_stock_movement_no_update"
        );
        let err_msg = format!("{}", update_res.unwrap_err());
        assert!(
            err_msg.contains("stock_movement é imutável") || err_msg.contains("append-only"),
            "Mensagem do erro deve expressar imutabilidade append-only: {err_msg}"
        );

        // Tentativa explícita de DELETE: deve falhar com RAISE(ABORT)
        let delete_res = sqlx::query("DELETE FROM stock_movement WHERE id = ?")
            .bind(mov_id)
            .execute(&pool)
            .await;
        assert!(
            delete_res.is_err(),
            "DELETE em stock_movement deve ser abortado pelo trigger trg_stock_movement_no_delete"
        );
        let del_err_msg = format!("{}", delete_res.unwrap_err());
        assert!(
            del_err_msg.contains("não podem ser excluídos"),
            "Mensagem do erro deve expressar proibição de exclusão: {del_err_msg}"
        );
    }

    #[tokio::test]
    async fn test_inventory_financial_redaction_across_roles_owner_stock_tech() {
        use eventrent_core::{
            CatalogListFilter, ControlMode, CoreServices, CreateEquipmentModelInput, SessionInfo,
        };

        let pool = init_memory_db().await.unwrap();
        let stores = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(stores.tenants.as_ref(), stores.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&stores, &tenant_id).await;
        eventrent_core::ensure_default_inventory(&tenant_id, stores.inventory.as_ref())
            .await
            .unwrap();

        let services = CoreServices::new(stores);
        let now = Utc::now().to_rfc3339();

        // Cadastra categoria
        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
             VALUES ('cat_fin_test', ?, 'Som', 'som', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // Provisiona usuários para foreign key de auditoria/criação
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES ('usr_owner_fin', ?, 'Proprietário', 'owner@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?),
                    ('usr_stock_fin', ?, 'Estoque', 'stock@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'warehouse'), 1, ?, ?),
                    ('usr_tech_fin', ?, 'Técnico', 'tech@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'technician'), 1, ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 1. Sessão de Proprietário (possui finance:read)
        let owner_session = SessionInfo {
            user_id: "usr_owner_fin".to_string(),
            tenant_id: tenant_id.clone(),
            name: "Proprietário".to_string(),
            email: "owner@test.local".to_string(),
            role_id: "role_owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "proprietario".to_string(),
            permissions: vec![
                "catalog:read".to_string(),
                "catalog:manage".to_string(),
                "warehouse:read".to_string(),
                "warehouse:operate".to_string(),
                "inventory:read".to_string(),
                "inventory:manage".to_string(),
                "finance:read".to_string(),
                "finance:manage".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        // 2. Sessão de Estoque (NÃO possui finance:read)
        let stock_session = SessionInfo {
            user_id: "usr_stock_fin".to_string(),
            tenant_id: tenant_id.clone(),
            name: "Estoque".to_string(),
            email: "stock@test.local".to_string(),
            role_id: "role_stock".to_string(),
            role_name: "Estoque".to_string(),
            role_slug: "estoque".to_string(),
            permissions: vec![
                "catalog:read".to_string(),
                "catalog:manage".to_string(),
                "warehouse:read".to_string(),
                "warehouse:operate".to_string(),
                "inventory:read".to_string(),
                "inventory:manage".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        // 3. Sessão de Técnico (NÃO possui finance:read)
        let tech_session = SessionInfo {
            user_id: "usr_tech_fin".to_string(),
            tenant_id: tenant_id.clone(),
            name: "Técnico".to_string(),
            email: "tech@test.local".to_string(),
            role_id: "role_tech".to_string(),
            role_name: "Técnico".to_string(),
            role_slug: "tecnico".to_string(),
            permissions: vec![
                "catalog:read".to_string(),
                "warehouse:read".to_string(),
                "inventory:read".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        // 1. Tentativa de criação de modelo com valores confidenciais via sessão de Estoque DEVE FALHAR (Forbidden)
        let forbidden_stock = services
            .create_equipment_model(
                &stock_session,
                &CreateEquipmentModelInput {
                    category_id: "cat_fin_test".to_string(),
                    brand_id: None,
                    name: "Subwoofer 18 polegadas".to_string(),
                    model_code: None,
                    sku: Some("SKU-SUB-18".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: Some(15000),
                    replacement_value_cents: Some(850000),
                    cost_price_cents: Some(420000),
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await;
        assert!(
            matches!(forbidden_stock, Err(CoreError::Forbidden(_))),
            "Estoque não pode definir campos financeiros no modelo"
        );

        // 2. Criação legítima pelo Proprietário com valores confidenciais
        let created_by_owner = services
            .create_equipment_model(
                &owner_session,
                &CreateEquipmentModelInput {
                    category_id: "cat_fin_test".to_string(),
                    brand_id: None,
                    name: "Subwoofer 18 polegadas".to_string(),
                    model_code: None,
                    sku: Some("SKU-SUB-18".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: Some(15000),
                    replacement_value_cents: Some(850000),
                    cost_price_cents: Some(420000),
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        assert_eq!(
            created_by_owner.model.cost_price_cents,
            Some(420000),
            "Proprietário deve ver cost_price_cents no retorno de criação"
        );
        assert_eq!(
            created_by_owner.model.replacement_value_cents,
            Some(850000),
            "Proprietário deve ver replacement_value_cents no retorno de criação"
        );

        let model_id = &created_by_owner.model.id;

        // A) get_equipment_model
        let model_owner = services
            .get_equipment_model(&owner_session, model_id)
            .await
            .unwrap();
        assert_eq!(model_owner.model.cost_price_cents, Some(420000));
        assert_eq!(model_owner.model.replacement_value_cents, Some(850000));

        let model_stock = services
            .get_equipment_model(&stock_session, model_id)
            .await
            .unwrap();
        assert_eq!(model_stock.model.cost_price_cents, None);
        assert_eq!(model_stock.model.replacement_value_cents, None);

        let model_tech = services
            .get_equipment_model(&tech_session, model_id)
            .await
            .unwrap();
        assert_eq!(model_tech.model.cost_price_cents, None);
        assert_eq!(model_tech.model.replacement_value_cents, None);

        // B) list_equipment_models
        let list_owner = services
            .list_equipment_models(&owner_session, &CatalogListFilter::default())
            .await
            .unwrap();
        let item_owner = list_owner
            .items
            .iter()
            .find(|i| &i.model.id == model_id)
            .unwrap();
        assert_eq!(item_owner.model.cost_price_cents, Some(420000));
        assert_eq!(item_owner.model.replacement_value_cents, Some(850000));

        let list_stock = services
            .list_equipment_models(&stock_session, &CatalogListFilter::default())
            .await
            .unwrap();
        let item_stock = list_stock
            .items
            .iter()
            .find(|i| &i.model.id == model_id)
            .unwrap();
        assert_eq!(item_stock.model.cost_price_cents, None);
        assert_eq!(item_stock.model.replacement_value_cents, None);

        let list_tech = services
            .list_equipment_models(&tech_session, &CatalogListFilter::default())
            .await
            .unwrap();
        let item_tech = list_tech
            .items
            .iter()
            .find(|i| &i.model.id == model_id)
            .unwrap();
        assert_eq!(item_tech.model.cost_price_cents, None);
        assert_eq!(item_tech.model.replacement_value_cents, None);
    }

    #[tokio::test]
    async fn test_inventory_block_control_mode_alteration_when_units_or_movements_exist() {
        use eventrent_core::{
            ControlMode, CoreError, CoreServices, CreateEquipmentModelInput,
            CreateEquipmentUnitInput, PhysicalCondition, RecordStockMovementInput, SessionInfo,
            StockMovementType, UpdateEquipmentModelInput,
        };

        let pool = init_memory_db().await.unwrap();
        let stores = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(stores.tenants.as_ref(), stores.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&stores, &tenant_id).await;
        let default_wh =
            eventrent_core::ensure_default_inventory(&tenant_id, stores.inventory.as_ref())
                .await
                .unwrap();

        let services = CoreServices::new(stores);
        let now = Utc::now().to_rfc3339();

        let session = SessionInfo {
            user_id: "usr_admin_cat".to_string(),
            tenant_id: tenant_id.clone(),
            name: "Admin Catálogo".to_string(),
            email: "admin@test.local".to_string(),
            role_id: "role_owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "proprietario".to_string(),
            permissions: vec![
                "catalog:read".to_string(),
                "catalog:manage".to_string(),
                "warehouse:read".to_string(),
                "warehouse:operate".to_string(),
                "inventory:read".to_string(),
                "inventory:manage".to_string(),
                "finance:read".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Admin', 'admin@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind("usr_admin_cat")
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
             VALUES ('cat_cm_test', ?, 'Estruturas', 'estruturas', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 1. Cenário A: Modelo com Unidade Física Serializada
        let model_a = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: "cat_cm_test".to_string(),
                    brand_id: None,
                    name: "Praticável Telescópico 2x1m".to_string(),
                    model_code: None,
                    sku: Some("SKU-PRAT-01".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        services
            .create_equipment_unit(
                &session,
                &CreateEquipmentUnitInput {
                    equipment_model_id: model_a.model.id.clone(),
                    warehouse_id: Some(default_wh.id.clone()),
                    serial_number: Some("SN-PRAT-100".to_string()),
                    physical_condition: Some(PhysicalCondition::New),
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    batch_id: None,
                    container_id: None,
                },
            )
            .await
            .unwrap();

        // Tentativa de alterar control_mode de Serialized para Quantity deve FALHAR
        let alter_err_a = services
            .update_equipment_model(
                &session,
                &model_a.model.id,
                &UpdateEquipmentModelInput {
                    category_id: "cat_cm_test".to_string(),
                    brand_id: None,
                    name: "Praticável Telescópico 2x1m".to_string(),
                    model_code: None,
                    sku: Some("SKU-PRAT-01".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Quantity,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                    expected_updated_at: model_a.model.updated_at.clone(),
                },
            )
            .await;
        assert!(matches!(alter_err_a, Err(CoreError::Validation(_))));

        // 2. Cenário B: Modelo com Movimentação de Estoque
        let model_b = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: "cat_cm_test".to_string(),
                    brand_id: None,
                    name: "Abraçadeira de Alumínio".to_string(),
                    model_code: None,
                    sku: Some("SKU-ABRAC-01".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Quantity,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        services
            .record_stock_movement(
                &session,
                &RecordStockMovementInput {
                    equipment_model_id: model_b.model.id.clone(),
                    from_warehouse_id: None,
                    to_warehouse_id: Some(default_wh.id.clone()),
                    movement_type: StockMovementType::PurchaseIn,
                    quantity: 100,
                    reason: "Compra de 100 abraçadeiras".to_string(),
                    reference_id: None,
                },
            )
            .await
            .unwrap();

        // Tentativa de alterar control_mode de Quantity para Serialized deve FALHAR
        let alter_err_b = services
            .update_equipment_model(
                &session,
                &model_b.model.id,
                &UpdateEquipmentModelInput {
                    category_id: "cat_cm_test".to_string(),
                    brand_id: None,
                    name: "Abraçadeira de Alumínio".to_string(),
                    model_code: None,
                    sku: Some("SKU-ABRAC-01".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                    expected_updated_at: model_b.model.updated_at.clone(),
                },
            )
            .await;
        assert!(matches!(alter_err_b, Err(CoreError::Validation(_))));

        // 3. Cenário C: Modelo sem Unidades e sem Movimentações
        let model_c = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: "cat_cm_test".to_string(),
                    brand_id: None,
                    name: "Talha Manual 1 Tonelada".to_string(),
                    model_code: None,
                    sku: Some("SKU-TALHA-01".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        // Alteração permitida com sucesso
        let updated_c = services
            .update_equipment_model(
                &session,
                &model_c.model.id,
                &UpdateEquipmentModelInput {
                    category_id: "cat_cm_test".to_string(),
                    brand_id: None,
                    name: "Talha Manual 1 Tonelada".to_string(),
                    model_code: None,
                    sku: Some("SKU-TALHA-01".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Quantity,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                    expected_updated_at: model_c.model.updated_at.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(updated_c.model.control_mode, ControlMode::Quantity);
    }

    #[tokio::test]
    async fn test_inventory_partial_unique_constraints_and_soft_delete() {
        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let default_wh =
            eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
                .await
                .unwrap();

        let now = Utc::now().to_rfc3339();

        // 1. Constraint parcial: warehouse.code único por tenant onde deleted_at IS NULL
        let wh_code_dup_err = sqlx::query(
            "INSERT INTO warehouse (id, tenant_id, name, code, is_default, active, created_at, updated_at)
             VALUES ('wh_dup_code', ?, 'Outro Principal', 'PRINCIPAL', 0, 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(&tenant_id)
        .execute(&pool)
        .await;
        assert!(
            wh_code_dup_err.is_err(),
            "Código de depósito duplicado ativo deve violar idx_warehouse_tenant_code_active"
        );

        // Soft delete no default permite novo com mesmo código
        sqlx::query("UPDATE warehouse SET deleted_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&default_wh.id)
            .execute(&pool)
            .await
            .unwrap();

        let wh_code_after_del = sqlx::query(
            "INSERT INTO warehouse (id, tenant_id, name, code, is_default, active, created_at, updated_at)
             VALUES ('wh_dup_code', ?, 'Outro Principal', 'PRINCIPAL', 1, 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(&tenant_id)
        .execute(&pool)
        .await;
        assert!(
            wh_code_after_del.is_ok(),
            "Após soft delete, mesmo código de depósito deve ser aceito"
        );

        // Prepara modelo e categoria para testes de unidades
        sqlx::query(
            "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
             VALUES ('cat_partial_test', ?, 'Luz', 'luz', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, created_at, updated_at)
             VALUES ('mod_m1', ?, 'cat_partial_test', 'Par LED 64', 'par led 64', 'par led 64', 'serialized', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, created_at, updated_at)
             VALUES ('mod_m2', ?, 'cat_partial_test', 'Strobo 1500W', 'strobo 1500w', 'strobo 1500w', 'serialized', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 2. Constraint parcial: equipment_unit.patrimony_tag único por tenant onde deleted_at IS NULL
        sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number, created_at, updated_at)
             VALUES ('u_01', ?, 'mod_m1', 'wh_dup_code', 'EQ999001', 'SN-AAA', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let dup_tag_err = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number, created_at, updated_at)
             VALUES ('u_02', ?, 'mod_m2', 'wh_dup_code', 'EQ999001', 'SN-BBB', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            dup_tag_err.is_err(),
            "Patrimônio duplicado ativo deve violar idx_equipment_unit_tenant_patrimony_active"
        );

        // 3. Constraint parcial: equipment_unit (tenant_id, equipment_model_id, serial_number) WHERE serial_number IS NOT NULL AND deleted_at IS NULL
        // Mesmo modelo com mesmo serial -> FALHA
        let dup_serial_same_model_err = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number, created_at, updated_at)
             VALUES ('u_03', ?, 'mod_m1', 'wh_dup_code', 'EQ999002', 'SN-AAA', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            dup_serial_same_model_err.is_err(),
            "Número de série duplicado no mesmo modelo deve violar idx_equipment_unit_tenant_model_serial_active"
        );

        // Modelo DIFERENTE com mesmo serial -> SUCESSO (série é única POR modelo)
        let dup_serial_diff_model_res = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number, created_at, updated_at)
             VALUES ('u_04', ?, 'mod_m2', 'wh_dup_code', 'EQ999003', 'SN-AAA', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            dup_serial_diff_model_res.is_ok(),
            "Mesmo número de série em modelos diferentes deve ser permitido"
        );

        // Serial NULL repetido no mesmo modelo -> SUCESSO (índice parcial filtra serial_number IS NOT NULL)
        let null_serial_1 = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number, created_at, updated_at)
             VALUES ('u_05', ?, 'mod_m1', 'wh_dup_code', 'EQ999004', NULL, ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(null_serial_1.is_ok());

        let null_serial_2 = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number, created_at, updated_at)
             VALUES ('u_06', ?, 'mod_m1', 'wh_dup_code', 'EQ999005', NULL, ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            null_serial_2.is_ok(),
            "Múltiplas unidades com serial NULL devem ser permitidas"
        );
    }

    #[tokio::test]
    async fn test_task3_batches_containers_and_label_templates_end_to_end() {
        use eventrent_core::{
            AssignUnitToContainerInput, BarcodeType, ContainerType, ControlMode,
            CreateCategoryInput, CreateEquipmentContainerInput, CreateEquipmentModelInput,
            CreateLabelTemplateInput, CreateUnitBatchInput, CreateWarehouseInput,
            EquipmentUnitFilter, MediaType, PhysicalCondition, PreviewBatchUnitsInput,
            RecordLabelPrintLogInput, SessionInfo, TransferContainerInput, PERM_CATALOG_MANAGE,
            PERM_CATALOG_READ, PERM_FINANCE_READ, PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let default_wh =
            eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
                .await
                .unwrap();

        let services = CoreServices::new(store.clone());

        let user_id = Uuid::now_v7().to_string();
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Proprietário', 'owner@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_id)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let session = SessionInfo {
            user_id: user_id.clone(),
            tenant_id: tenant_id.clone(),
            name: "Proprietário".to_string(),
            email: "owner@eventrent.local".to_string(),
            role_id: "role_owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "owner".to_string(),
            permissions: vec![
                PERM_CATALOG_READ.to_string(),
                PERM_CATALOG_MANAGE.to_string(),
                PERM_INVENTORY_READ.to_string(),
                PERM_INVENTORY_MANAGE.to_string(),
                PERM_FINANCE_READ.to_string(),
                "finance:manage".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        // 1. Cria Categoria com label_code e label_pattern
        let cat = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Iluminação".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("ILU".to_string()),
                    label_pattern: Some("{CAT}-{ANO}-{SEQ:4}".to_string()),
                    active: true,
                },
            )
            .await
            .unwrap();

        // 2. Cria Modelo Serializado
        let model = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: cat.id.clone(),
                    brand_id: None,
                    name: "Moving Head Spot 300W".to_string(),
                    model_code: Some("MHS300".to_string()),
                    sku: Some("ILU-MHS-300".to_string()),
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: Some(15.0),
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: Some(350),
                    voltage: None,
                    amperage: None,
                    requires_case: true,
                    units_per_case: Some(2),
                    daily_rate_cents: Some(12000),
                    replacement_value_cents: Some(450000),
                    cost_price_cents: Some(300000),
                    label_code: Some("SPOT".to_string()),
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        let model_id = model.model.id.clone();

        // 3. Testa Pré-visualização de Etiquetas
        let preview = services
            .preview_batch_units(
                &session,
                &PreviewBatchUnitsInput {
                    equipment_model_id: model_id.clone(),
                    quantity: 3,
                    custom_label_pattern: None,
                    units_per_case: None,
                },
            )
            .await
            .unwrap();

        assert_eq!(preview.counter_key, "ILU-2026");
        assert_eq!(preview.tags.len(), 3);
        assert_eq!(preview.tags[0].sequence_number, 1);
        assert_eq!(preview.tags[0].patrimony_tag, "ILU-2026-0001");
        assert_eq!(preview.tags[1].patrimony_tag, "ILU-2026-0002");
        assert_eq!(preview.tags[2].patrimony_tag, "ILU-2026-0003");

        // O peek antes do batch ainda é 0 (preview não avança o contador)
        let peek_before = store
            .inventory
            .peek_patrimony_counter(&tenant_id, &preview.counter_key)
            .await
            .unwrap();
        assert_eq!(peek_before, 0);

        // 4. Criação do Lote com 3 unidades
        let batch = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-task3-001".to_string(),
                    equipment_model_id: model_id.clone(),
                    warehouse_id: default_wh.id.clone(),
                    quantity: 3,
                    total_cost_cents: Some(900000),
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: Some("NF-9988".to_string()),
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: Some("Lote inicial recebido".to_string()),
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: Some(vec![
                        "SN-SPOT-01".to_string(),
                        "SN-SPOT-02".to_string(),
                        "SN-SPOT-03".to_string(),
                    ]),
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();

        assert_eq!(batch.quantity, 3);

        // O contador agora avançou para 3
        let peek_after = store
            .inventory
            .peek_patrimony_counter(&tenant_id, "ILU-2026")
            .await
            .unwrap();
        assert_eq!(peek_after, 3);

        // As 3 unidades foram criadas com seus patrimônios e batch_id
        let units_in_batch = services
            .list_equipment_units(
                &session,
                &EquipmentUnitFilter {
                    batch_id: Some(batch.id.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(units_in_batch.items.len(), 3);
        assert_eq!(units_in_batch.items[0].unit.patrimony_tag, "ILU-2026-0001");
        assert_eq!(units_in_batch.items[1].unit.patrimony_tag, "ILU-2026-0002");
        assert_eq!(units_in_batch.items[2].unit.patrimony_tag, "ILU-2026-0003");

        // O saldo do depósito aumentou em 3
        let balance = services
            .get_stock_balance(&session, &default_wh.id, &model_id)
            .await
            .unwrap();
        assert_eq!(balance.quantity_on_hand, 3);

        // 5. Contêineres e Flight Cases
        let container = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: Some("CASE-01".to_string()),
                    name: "Flight Case Duplo MHS".to_string(),
                    container_type: ContainerType::FlightCase,
                    current_warehouse_id: default_wh.id.clone(),
                    capacity: Some(2),
                    notes: Some("Case com rodízios azuis".to_string()),
                },
            )
            .await
            .unwrap();

        let unit1_id = units_in_batch.items[0].unit.id.clone();
        let unit2_id = units_in_batch.items[1].unit.id.clone();
        let unit3_id = units_in_batch.items[2].unit.id.clone();

        // Empacota 2 unidades no contêiner
        services
            .assign_unit_to_container(
                &session,
                &AssignUnitToContainerInput {
                    unit_id: unit1_id.clone(),
                    container_id: Some(container.id.clone()),
                },
            )
            .await
            .unwrap();

        services
            .assign_unit_to_container(
                &session,
                &AssignUnitToContainerInput {
                    unit_id: unit2_id.clone(),
                    container_id: Some(container.id.clone()),
                },
            )
            .await
            .unwrap();

        // Tentativa de empacotar 3ª unidade excede capacidade (capacidade = 2)
        let excede_cap = services
            .assign_unit_to_container(
                &session,
                &AssignUnitToContainerInput {
                    unit_id: unit3_id.clone(),
                    container_id: Some(container.id.clone()),
                },
            )
            .await;
        assert!(excede_cap.is_err(), "Deve falhar por capacidade excedida");

        // 6. Transferência Conjunta do Contêiner para Segundo Depósito
        let wh2 = services
            .create_warehouse(
                &session,
                &CreateWarehouseInput {
                    name: "Filial Galpão B".to_string(),
                    code: "GALPAO-B".to_string(),
                    description: None,
                    address_line1: None,
                    address_line2: None,
                    city: None,
                    state: None,
                    postal_code: None,
                    is_default: Some(false),
                },
            )
            .await
            .unwrap();

        let transferred = services
            .transfer_container(
                &session,
                &TransferContainerInput {
                    container_id: container.id.clone(),
                    destination_warehouse_id: wh2.id.clone(),
                    reason: Some("Envio de case para evento".to_string()),
                },
            )
            .await
            .unwrap();

        assert_eq!(transferred.current_warehouse_id, wh2.id);

        // Ambas as unidades dentro do contêiner agora pertencem ao wh2
        let u1_after = services
            .get_equipment_unit(&session, &unit1_id)
            .await
            .unwrap();
        let u2_after = services
            .get_equipment_unit(&session, &unit2_id)
            .await
            .unwrap();
        assert_eq!(u1_after.unit.warehouse_id, wh2.id);
        assert_eq!(u2_after.unit.warehouse_id, wh2.id);

        // A unidade 3 (não empacotada) continua no default_wh
        let u3_after = services
            .get_equipment_unit(&session, &unit3_id)
            .await
            .unwrap();
        assert_eq!(u3_after.unit.warehouse_id, default_wh.id);

        // Saldo no default_wh caiu para 1, e no wh2 subiu para 2
        let bal1 = services
            .get_stock_balance(&session, &default_wh.id, &model_id)
            .await
            .unwrap();
        let bal2 = services
            .get_stock_balance(&session, &wh2.id, &model_id)
            .await
            .unwrap();
        assert_eq!(bal1.quantity_on_hand, 1);
        assert_eq!(bal2.quantity_on_hand, 2);

        // 7. Templates de Etiquetas e Print Log Append-Only
        let template = services
            .create_label_template(
                &session,
                &CreateLabelTemplateInput {
                    name: "Zebra 50x30 Rolo".to_string(),
                    description: None,
                    media_type: MediaType::Roll,
                    width_mm: 50.0,
                    height_mm: 30.0,
                    columns: Some(1),
                    rows: Some(1),
                    horizontal_pitch_mm: None,
                    vertical_pitch_mm: None,
                    top_margin_mm: Some(0.0),
                    left_margin_mm: Some(0.0),
                    include_barcode: Some(true),
                    barcode_type: Some(BarcodeType::Code128),
                    include_qr: Some(true),
                    include_logo: Some(false),
                    include_model_name: Some(true),
                    include_serial_number: Some(true),
                    layout_fields: None,
                    is_default: Some(true),
                },
            )
            .await
            .unwrap();
        assert!(
            !template.layout_fields.is_empty(),
            "Layout padrão seguro deve ser preenchido automaticamente"
        );

        // R1: Rejeição no serviço para injeção HTML/CSS/URL e valores fora de faixa
        for bad_name in [
            "<script>alert(1)</script>",
            "url(https://evil.test/x)",
            "javascript:alert(1)",
            "@import 'evil.css'",
        ] {
            let err = services
                .create_label_template(
                    &session,
                    &CreateLabelTemplateInput {
                        name: bad_name.to_string(),
                        description: None,
                        media_type: MediaType::Roll,
                        width_mm: 50.0,
                        height_mm: 30.0,
                        columns: Some(1),
                        rows: Some(1),
                        horizontal_pitch_mm: None,
                        vertical_pitch_mm: None,
                        top_margin_mm: Some(0.0),
                        left_margin_mm: Some(0.0),
                        include_barcode: Some(true),
                        barcode_type: Some(BarcodeType::Code128),
                        include_qr: Some(true),
                        include_logo: Some(false),
                        include_model_name: Some(true),
                        include_serial_number: Some(true),
                        layout_fields: None,
                        is_default: Some(false),
                    },
                )
                .await;
            assert!(
                err.is_err(),
                "Template com texto malicioso '{bad_name}' deveria ser rejeitado"
            );
        }

        let bad_font_err = services
            .create_label_template(
                &session,
                &CreateLabelTemplateInput {
                    name: "Fonte Invalida".to_string(),
                    description: None,
                    media_type: MediaType::Roll,
                    width_mm: 50.0,
                    height_mm: 30.0,
                    columns: Some(1),
                    rows: Some(1),
                    horizontal_pitch_mm: None,
                    vertical_pitch_mm: None,
                    top_margin_mm: Some(0.0),
                    left_margin_mm: Some(0.0),
                    include_barcode: Some(true),
                    barcode_type: Some(BarcodeType::Code128),
                    include_qr: Some(true),
                    include_logo: Some(false),
                    include_model_name: Some(true),
                    include_serial_number: Some(true),
                    layout_fields: Some(vec![eventrent_core::LabelLayoutField {
                        field: eventrent_core::LabelFieldName::PatrimonyTag,
                        x_mm: 2.0,
                        y_mm: 2.0,
                        width_mm: 20.0,
                        height_mm: 6.0,
                        font_size_pt: 60.0,
                        align: eventrent_core::LabelTextAlign::Center,
                        bold: true,
                    }]),
                    is_default: Some(false),
                },
            )
            .await;
        assert!(
            bad_font_err.is_err(),
            "Fonte acima de 48 pt deve ser rejeitada"
        );

        let print_log = services
            .record_label_print_log(
                &session,
                &RecordLabelPrintLogInput {
                    template_id: Some(template.id.clone()),
                    unit_ids: vec![unit1_id.clone(), unit2_id.clone()],
                    batch_id: Some(batch.id.clone()),
                    reprint_of: None,
                    total_printed: 2,
                },
            )
            .await
            .unwrap();

        assert_eq!(print_log.total_printed, 2);

        // Trigger append-only no banco impede alteração ou deleção do log de impressão
        let update_log_err =
            sqlx::query("UPDATE label_print_log SET total_printed = 10 WHERE id = ?")
                .bind(&print_log.id)
                .execute(&pool)
                .await;
        assert!(
            update_log_err.is_err(),
            "Trigger deve impedir UPDATE em label_print_log"
        );

        let delete_log_err = sqlx::query("DELETE FROM label_print_log WHERE id = ?")
            .bind(&print_log.id)
            .execute(&pool)
            .await;
        assert!(
            delete_log_err.is_err(),
            "Trigger deve impedir DELETE em label_print_log"
        );
    }

    #[tokio::test]
    async fn test_r2_composite_fk_rejects_cross_tenant_container_and_batch() {
        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_a = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_a).await;
        let wh_a = eventrent_core::ensure_default_inventory(&tenant_a, store.inventory.as_ref())
            .await
            .unwrap();

        let now = Utc::now().to_rfc3339();
        let tenant_b = "tenant_b_isolation_r2";
        sqlx::query(
            "INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at)
             VALUES (?, ?, 'Empresa B', 'empresa-b', ?, ?)",
        )
        .bind(tenant_b)
        .bind(tenant_b)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
        contract_system_roles(&store, tenant_b).await;
        let wh_b = eventrent_core::ensure_default_inventory(tenant_b, store.inventory.as_ref())
            .await
            .unwrap();

        // Provisiona categoria, modelo, usuário, lote e contêiner em Tenant A e Tenant B
        for (tid, suffix) in [(&tenant_a as &str, "a"), (tenant_b, "b")] {
            sqlx::query(
                "INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at)
                 VALUES (?, ?, 'Som', 'som', ?, ?)",
            )
            .bind(format!("cat_{suffix}"))
            .bind(tid)
            .bind(&now)
            .bind(&now)
            .execute(&pool)
            .await
            .unwrap();

            sqlx::query(
                "INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, created_at, updated_at)
                 VALUES (?, ?, ?, 'Caixa Ativa', 'caixa ativa', 'caixa ativa', 'serialized', ?, ?)",
            )
            .bind(format!("mod_{suffix}"))
            .bind(tid)
            .bind(format!("cat_{suffix}"))
            .bind(&now)
            .bind(&now)
            .execute(&pool)
            .await
            .unwrap();

            let role_id: String =
                sqlx::query_scalar("SELECT id FROM role WHERE tenant_id = ? LIMIT 1")
                    .bind(tid)
                    .fetch_one(&pool)
                    .await
                    .unwrap();

            sqlx::query(
                "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
                 VALUES (?, ?, 'Op', ?, 'hash', ?, 1, ?, ?)",
            )
            .bind(format!("usr_{suffix}"))
            .bind(tid)
            .bind(format!("op_{suffix}@test.local"))
            .bind(&role_id)
            .bind(&now)
            .bind(&now)
            .execute(&pool)
            .await
            .unwrap();

            sqlx::query(
                "INSERT INTO unit_batch (id, tenant_id, request_id, equipment_model_id, quantity, prefix_applied, created_at, created_by)
                 VALUES (?, ?, ?, ?, 2, 'EQ', ?, ?)",
            )
            .bind(format!("batch_{suffix}"))
            .bind(tid)
            .bind(format!("req_r2_{suffix}"))
            .bind(format!("mod_{suffix}"))
            .bind(&now)
            .bind(format!("usr_{suffix}"))
            .execute(&pool)
            .await
            .unwrap();
        }

        sqlx::query(
            "INSERT INTO equipment_container (id, tenant_id, code, name, container_type, capacity, current_warehouse_id, created_at, updated_at)
             VALUES ('cont_a', ?, 'CASE-A1', 'Case A', 'flight_case', 4, ?, ?, ?)",
        )
        .bind(&tenant_a)
        .bind(&wh_a.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO equipment_container (id, tenant_id, code, name, container_type, capacity, current_warehouse_id, created_at, updated_at)
             VALUES ('cont_b', ?, 'CASE-B1', 'Case B', 'flight_case', 4, ?, ?, ?)",
        )
        .bind(tenant_b)
        .bind(&wh_b.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 1. Unidade do Tenant A apontando para contêiner do Tenant B DEVE ser rejeitada pela FK composta
        let cross_container_err = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, container_id, created_at, updated_at)
             VALUES ('unit_cross_c', ?, 'mod_a', ?, 'EQ000001', 'cont_b', ?, ?)",
        )
        .bind(&tenant_a)
        .bind(&wh_a.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            cross_container_err.is_err(),
            "FK composta (tenant_id, container_id) deve rejeitar contêiner de outro tenant"
        );

        // 2. Unidade do Tenant A apontando para lote do Tenant B DEVE ser rejeitada pela FK composta
        let cross_batch_err = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, batch_id, created_at, updated_at)
             VALUES ('unit_cross_b', ?, 'mod_a', ?, 'EQ000002', 'batch_b', ?, ?)",
        )
        .bind(&tenant_a)
        .bind(&wh_a.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            cross_batch_err.is_err(),
            "FK composta (tenant_id, batch_id) deve rejeitar lote de outro tenant"
        );

        // 3. Unidade do Tenant A com lote e contêiner do próprio Tenant A funciona
        sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, batch_id, container_id, created_at, updated_at)
             VALUES ('unit_ok_a', ?, 'mod_a', ?, 'EQ000003', 'batch_a', 'cont_a', ?, ?)",
        )
        .bind(&tenant_a)
        .bind(&wh_a.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        // 4. Sem ON DELETE SET NULL: apagar lote ou contêiner referenciado é rejeitado (ON DELETE RESTRICT)
        let del_batch_err = sqlx::query("DELETE FROM unit_batch WHERE id = 'batch_a'")
            .execute(&pool)
            .await;
        assert!(
            del_batch_err.is_err(),
            "ON DELETE RESTRICT deve impedir remoção física de unit_batch referenciado"
        );

        let del_cont_err = sqlx::query("DELETE FROM equipment_container WHERE id = 'cont_a'")
            .execute(&pool)
            .await;
        assert!(
            del_cont_err.is_err(),
            "ON DELETE RESTRICT deve impedir remoção física de equipment_container referenciado"
        );
    }

    #[tokio::test]
    async fn test_r3_batch_idempotency_cost_splitting_container_auto_tag_and_format_checks() {
        use eventrent_core::{
            ContainerStatus, ContainerType, ControlMode, CreateCategoryInput,
            CreateEquipmentContainerInput, CreateEquipmentModelInput, CreateUnitBatchInput,
            EquipmentUnitFilter, PhysicalCondition, RecordLabelPrintLogInput, SessionInfo,
            PERM_CATALOG_MANAGE, PERM_CATALOG_READ, PERM_FINANCE_READ, PERM_INVENTORY_MANAGE,
            PERM_INVENTORY_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let wh = eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        let services = CoreServices::new(store.clone());
        let user_id = Uuid::now_v7().to_string();
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Owner R3', 'owner.r3@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_id)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let session = SessionInfo {
            user_id: user_id.clone(),
            tenant_id: tenant_id.clone(),
            name: "Owner R3".to_string(),
            email: "owner.r3@local.test".to_string(),
            role_id: "role_owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "owner".to_string(),
            permissions: vec![
                PERM_CATALOG_READ.to_string(),
                PERM_CATALOG_MANAGE.to_string(),
                PERM_INVENTORY_READ.to_string(),
                PERM_INVENTORY_MANAGE.to_string(),
                PERM_FINANCE_READ.to_string(),
                "finance:manage".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        // 1. Validação de label_code (maiúsculas e dígitos, 1 a 8 caracteres)
        let bad_code = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Cat Bad".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("abc123".to_string()), // minúscula rejeitada
                    label_pattern: None,
                    active: true,
                },
            )
            .await;
        assert!(bad_code.is_err(), "label_code minúsculo deve ser rejeitado");

        let too_long = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Cat Long".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("ABCDEFGHI".to_string()), // 9 caracteres
                    label_pattern: None,
                    active: true,
                },
            )
            .await;
        assert!(
            too_long.is_err(),
            "label_code com > 8 chars deve ser rejeitado"
        );

        let cat = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Iluminação".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("PLI".to_string()),
                    label_pattern: Some("{CAT}-{SEQ:4}".to_string()),
                    active: true,
                },
            )
            .await
            .unwrap();

        let model = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: cat.id.clone(),
                    brand_id: None,
                    name: "Par LED RGBWA".to_string(),
                    model_code: Some("PAR18".to_string()),
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: true,
                    units_per_case: Some(6),
                    daily_rate_cents: Some(5000),
                    replacement_value_cents: Some(50000),
                    cost_price_cents: Some(33333),
                    label_code: Some("PAR18".to_string()),
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();
        let model_id = model.model.id.clone();

        // 2. Divisão exata do custo em centavos (1000 / 3 = 334, 333, 333) + Idempotência por request_id
        let batch_input = CreateUnitBatchInput {
            request_id: "req-idemp-cost-001".to_string(),
            equipment_model_id: model_id.clone(),
            warehouse_id: wh.id.clone(),
            quantity: 3,
            total_cost_cents: Some(1000),
            cost_price_cents: None,
            supplier_id: None,
            invoice_number: Some("NF-1000".to_string()),
            acquisition_date: Some("2026-06-01".to_string()),
            warranty_expires_at: None,
            notes: Some("Teste de divisão e idempotência".to_string()),
            physical_condition: Some(PhysicalCondition::New),
            initial_serial_numbers: None,
            custom_label_pattern: None,
            container_id: None,
            distribute_into_cases: None,
        };

        let batch1 = services
            .create_unit_batch(&session, &batch_input)
            .await
            .unwrap();
        // Repetir com o MESMO request_id devolve exatamente o MESMO lote
        let batch2 = services
            .create_unit_batch(&session, &batch_input)
            .await
            .unwrap();
        assert_eq!(batch1.id, batch2.id);
        assert_eq!(batch1.total_cost_cents, Some(1000));

        let units = services
            .list_equipment_units(
                &session,
                &EquipmentUnitFilter {
                    batch_id: Some(batch1.id.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            units.items.len(),
            3,
            "Idempotência não deve criar unidades duplicadas"
        );
        let costs: Vec<i64> = units
            .items
            .iter()
            .map(|u| u.unit.acquisition_cost_cents.unwrap())
            .collect();
        assert_eq!(costs, vec![334, 333, 333]);
        assert_eq!(costs.iter().sum::<i64>(), 1000);

        // 3. Contêiner com etiqueta automática pela chave padrão "CASE" + status active + rejeição de duplicata
        let c1 = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Par LED #1".to_string(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(6),
                    current_warehouse_id: wh.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(c1.code, "CASE-0001");
        assert_eq!(c1.status, ContainerStatus::Active);

        let c2 = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Par LED #2".to_string(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(6),
                    current_warehouse_id: wh.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(c2.code, "CASE-0002");

        // Etiqueta duplicada no contêiner deve falhar
        let dup_container = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: Some("CASE-0001".to_string()),
                    name: "Case Duplicado".to_string(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(6),
                    current_warehouse_id: wh.id.clone(),
                    notes: None,
                },
            )
            .await;
        assert!(
            dup_container.is_err(),
            "Etiqueta duplicada de contêiner deve falhar"
        );

        // Etiqueta patrimonial duplicada em equipment_unit deve falhar no banco
        let dup_unit_tag = sqlx::query(
            "INSERT INTO equipment_unit (id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, created_at, updated_at)
             VALUES ('unit_dup_tag', ?, ?, ?, 'PLI-0001', ?, ?)",
        )
        .bind(&tenant_id)
        .bind(&model_id)
        .bind(&wh.id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await;
        assert!(
            dup_unit_tag.is_err(),
            "Etiqueta patrimonial duplicada deve ser rejeitada pelo índice único parcial"
        );

        // 4. label_print_log: limite de 500 ids e coluna reprint_of
        let too_many_ids: Vec<String> = (0..501).map(|i| format!("u_{i}")).collect();
        let over_limit = services
            .record_label_print_log(
                &session,
                &RecordLabelPrintLogInput {
                    template_id: None,
                    unit_ids: too_many_ids,
                    batch_id: Some(batch1.id.clone()),
                    reprint_of: None,
                    total_printed: 500,
                },
            )
            .await;
        assert!(
            over_limit.is_err(),
            "Mais de 500 unit_ids no log de impressão deve ser rejeitado"
        );

        let log1 = services
            .record_label_print_log(
                &session,
                &RecordLabelPrintLogInput {
                    template_id: None,
                    unit_ids: vec![units.items[0].unit.id.clone()],
                    batch_id: Some(batch1.id.clone()),
                    reprint_of: None,
                    total_printed: 1,
                },
            )
            .await
            .unwrap();
        let log2 = services
            .record_label_print_log(
                &session,
                &RecordLabelPrintLogInput {
                    template_id: None,
                    unit_ids: vec![units.items[0].unit.id.clone()],
                    batch_id: Some(batch1.id.clone()),
                    reprint_of: Some(log1.id.clone()),
                    total_printed: 1,
                },
            )
            .await
            .unwrap();
        assert_eq!(log2.reprint_of.as_deref(), Some(log1.id.as_str()));
    }

    #[tokio::test]
    async fn test_r4_concurrency_8_batches_of_50_disjoint_contiguous_blocks() {
        use eventrent_core::{
            ControlMode, CreateCategoryInput, CreateEquipmentModelInput, CreateUnitBatchInput,
            PhysicalCondition, SessionInfo, PERM_CATALOG_MANAGE, PERM_CATALOG_READ,
            PERM_FINANCE_READ, PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ,
        };

        let db_path = std::env::temp_dir().join(format!("eventrent_r4_8x50_{}.db", Uuid::now_v7()));
        let pool = init_db(&db_path).await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let wh = eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        let services = std::sync::Arc::new(CoreServices::new(store.clone()));
        let user_id = Uuid::now_v7().to_string();
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Owner R4', 'owner.r4.conc@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_id)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let session = SessionInfo {
            user_id: user_id.clone(),
            tenant_id: tenant_id.clone(),
            name: "Owner R4".to_string(),
            email: "owner.r4.conc@local.test".to_string(),
            role_id: "role_owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "owner".to_string(),
            permissions: vec![
                PERM_CATALOG_READ.to_string(),
                PERM_CATALOG_MANAGE.to_string(),
                PERM_INVENTORY_READ.to_string(),
                PERM_INVENTORY_MANAGE.to_string(),
                PERM_FINANCE_READ.to_string(),
                "finance:manage".to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let cat = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Iluminação".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("CONC".to_string()),
                    label_pattern: Some("{CAT}-{SEQ:4}".to_string()),
                    active: true,
                },
            )
            .await
            .unwrap();

        let model = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: cat.id.clone(),
                    brand_id: None,
                    name: "Par LED Concorrência".to_string(),
                    model_code: Some("PLC".to_string()),
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: Some("PLC".to_string()),
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();
        let model_id = model.model.id.clone();

        // Dispara 8 lotes simultâneos de 50 unidades (= 400 unidades) em banco SQLite WAL multi-conexão
        let mut handles = Vec::with_capacity(8);
        for idx in 0..8 {
            let svc = services.clone();
            let sess = session.clone();
            let mid = model_id.clone();
            let wid = wh.id.clone();
            handles.push(tokio::spawn(async move {
                svc.create_unit_batch(
                    &sess,
                    &CreateUnitBatchInput {
                        request_id: format!("req-conc-8x50-{idx}"),
                        equipment_model_id: mid,
                        warehouse_id: wid,
                        quantity: 50,
                        total_cost_cents: Some(50000),
                        cost_price_cents: None,
                        supplier_id: None,
                        invoice_number: Some(format!("NF-CONC-{idx}")),
                        acquisition_date: None,
                        warranty_expires_at: None,
                        notes: None,
                        physical_condition: Some(PhysicalCondition::New),
                        initial_serial_numbers: None,
                        custom_label_pattern: None,
                        container_id: None,
                        distribute_into_cases: None,
                    },
                )
                .await
            }));
        }

        let mut batch_ids = Vec::with_capacity(8);
        for h in handles {
            let batch = h
                .await
                .unwrap()
                .expect("Lote concorrente 8x50 deve concluir sem erro");
            batch_ids.push(batch.id);
        }

        // Verifica que cada um dos 8 lotes produziu bloco disjunto e contíguo de 50 etiquetas
        let mut all_seqs: Vec<i64> = Vec::with_capacity(400);
        for bid in &batch_ids {
            let tags: Vec<String> = sqlx::query_scalar(
                "SELECT patrimony_tag FROM equipment_unit WHERE tenant_id = ? AND batch_id = ? ORDER BY patrimony_tag ASC",
            )
            .bind(&tenant_id)
            .bind(bid)
            .fetch_all(&pool)
            .await
            .unwrap();
            assert_eq!(tags.len(), 50);

            let seqs: Vec<i64> = tags
                .iter()
                .map(|t| t.strip_prefix("CONC-").unwrap().parse::<i64>().unwrap())
                .collect();
            let min_s = seqs[0];
            let expected_block: Vec<i64> = (min_s..min_s + 50).collect();
            assert_eq!(
                seqs, expected_block,
                "Cada lote deve receber um bloco contíguo de 50 números"
            );
            all_seqs.extend(seqs);

            // Verifica 50 movimentos PurchaseIn (1 por unidade) com reference_id = batch_id
            let mov_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM stock_movement WHERE tenant_id = ? AND reference_id = ? AND movement_type = 'purchase_in' AND equipment_unit_id IS NOT NULL AND quantity = 1",
            )
            .bind(&tenant_id)
            .bind(bid)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(mov_count, 50);
        }

        all_seqs.sort();
        let expected_all: Vec<i64> = (1..=400).collect();
        assert_eq!(
            all_seqs, expected_all,
            "8 lotes simultâneos de 50 devem gerar exatamente 1..=400 sem duplicatas nem lacunas"
        );

        let balance = services
            .get_stock_balance(&session, &wh.id, &model_id)
            .await
            .unwrap();
        assert_eq!(balance.quantity_on_hand, 400);

        // Exatamente 8 linhas de auditoria (1 por lote), sem expor valores financeiros
        let audit_msgs: Vec<String> = sqlx::query_scalar(
            "SELECT summary FROM audit_log WHERE tenant_id = ? AND action = 'unit_batch:create'",
        )
        .bind(&tenant_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(audit_msgs.len(), 8);
        for msg in &audit_msgs {
            assert!(
                !msg.contains("50000"),
                "Auditoria nunca deve conter valores financeiros"
            );
        }

        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(db_path.with_extension("db-wal"));
        let _ = std::fs::remove_file(db_path.with_extension("db-shm"));
    }

    #[tokio::test]
    async fn test_r4_rollback_preserves_counter_and_seq_overflow_rejected() {
        use eventrent_core::{
            ControlMode, CreateCategoryInput, CreateEquipmentModelInput, CreateUnitBatchInput,
            PhysicalCondition, SessionInfo, PERM_CATALOG_MANAGE, PERM_CATALOG_READ,
            PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let wh = eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        let services = CoreServices::new(store.clone());
        let user_id = Uuid::now_v7().to_string();
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Owner Rollback', 'owner.rb@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_id)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let session = SessionInfo {
            user_id,
            tenant_id: tenant_id.clone(),
            name: "Owner Rollback".to_string(),
            email: "owner.rb@local.test".to_string(),
            role_id: "role_owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "owner".to_string(),
            permissions: vec![
                PERM_CATALOG_READ.to_string(),
                PERM_CATALOG_MANAGE.to_string(),
                PERM_INVENTORY_READ.to_string(),
                PERM_INVENTORY_MANAGE.to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let cat = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Audio".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("RB".to_string()),
                    label_pattern: Some("{CAT}-{SEQ:3}".to_string()),
                    active: true,
                },
            )
            .await
            .unwrap();

        let model = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: cat.id.clone(),
                    brand_id: None,
                    name: "Microfone SM58".to_string(),
                    model_code: Some("SM58".to_string()),
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: Some("SM58".to_string()),
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();
        let model_id = model.model.id.clone();

        // 1. Cria lote inicial de 2 unidades (RB-001, RB-002) com SN-01 e SN-02
        services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-rb-1".to_string(),
                    equipment_model_id: model_id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 2,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: Some(vec!["SN-01".to_string(), "SN-02".to_string()]),
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .inventory
                .peek_patrimony_counter(&tenant_id, "RB")
                .await
                .unwrap(),
            2
        );

        // 2. Tenta criar lote de 3 unidades com SN-01 duplicado na 2ª unidade -> falha no meio e faz rollback
        let failed = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-rb-fail".to_string(),
                    equipment_model_id: model_id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 3,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: Some(vec![
                        "SN-03".to_string(),
                        "SN-01".to_string(), // colisão proposital na 2ª unidade!
                        "SN-04".to_string(),
                    ]),
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await;
        assert!(failed.is_err(), "Lote com série duplicada deve falhar");

        // Rollback devolveu o contador para 2 (nenhuma lacuna) e saldo permanece 2
        assert_eq!(
            store
                .inventory
                .peek_patrimony_counter(&tenant_id, "RB")
                .await
                .unwrap(),
            2,
            "Rollback de lote deve devolver o contador sem deixar lacunas"
        );
        let bal = services
            .get_stock_balance(&session, &wh.id, &model_id)
            .await
            .unwrap();
        assert_eq!(bal.quantity_on_hand, 2);

        // 3. Próximo lote válido continua exatamente em RB-003 (sem lacuna)
        let batch_next = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-rb-2".to_string(),
                    equipment_model_id: model_id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 1,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: Some(vec!["SN-03".to_string()]),
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();
        let next_tag: String =
            sqlx::query_scalar("SELECT patrimony_tag FROM equipment_unit WHERE batch_id = ?")
                .bind(&batch_next.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(next_tag, "RB-003");

        // 4. Transbordo de largura {SEQ:3}: avança contador para 998 -> 999 funciona -> 1000 gera erro claro + rollback
        sqlx::query("UPDATE patrimony_counter SET last_number = 998 WHERE tenant_id = ? AND counter_key = 'RB'")
            .bind(&tenant_id)
            .execute(&pool)
            .await
            .unwrap();

        let batch_999 = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-rb-999".to_string(),
                    equipment_model_id: model_id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 1,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();
        let tag_999: String =
            sqlx::query_scalar("SELECT patrimony_tag FROM equipment_unit WHERE batch_id = ?")
                .bind(&batch_999.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(tag_999, "RB-999");

        let overflow_err = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-rb-1000".to_string(),
                    equipment_model_id: model_id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 1,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await;
        assert!(
            overflow_err.is_err(),
            "Transbordo de {{SEQ:3}} (1000 > 999) deve retornar erro claro"
        );
        let msg = overflow_err.unwrap_err().to_string();
        assert!(
            msg.contains("999") && msg.contains("SEQ:3"),
            "Mensagem de transbordo deve ser clara: {msg}"
        );
        assert_eq!(
            store
                .inventory
                .peek_patrimony_counter(&tenant_id, "RB")
                .await
                .unwrap(),
            999,
            "Contador deve permanecer em 999 após rollback do transbordo"
        );
    }

    #[tokio::test]
    async fn test_r4_batch_of_500_single_tx_and_container_invariants() {
        use eventrent_core::{
            AssignUnitToContainerInput, ContainerType, ControlMode, CreateCategoryInput,
            CreateEquipmentContainerInput, CreateEquipmentModelInput, CreateUnitBatchInput,
            CreateWarehouseInput, PhysicalCondition, SessionInfo, TransferContainerInput,
            PERM_CATALOG_MANAGE, PERM_CATALOG_READ, PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let wh1 = eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        let services = CoreServices::new(store.clone());
        let user_id = Uuid::now_v7().to_string();
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Owner 500', 'owner.500@local.test', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_id)
        .bind(&tenant_id)
        .bind(&tenant_id)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        let session = SessionInfo {
            user_id,
            tenant_id: tenant_id.clone(),
            name: "Owner 500".to_string(),
            email: "owner.500@local.test".to_string(),
            role_id: "role_owner".to_string(),
            role_name: "Proprietário".to_string(),
            role_slug: "owner".to_string(),
            permissions: vec![
                PERM_CATALOG_READ.to_string(),
                PERM_CATALOG_MANAGE.to_string(),
                PERM_INVENTORY_READ.to_string(),
                PERM_INVENTORY_MANAGE.to_string(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let cat = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Cabos".to_string(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("CAB".to_string()),
                    label_pattern: Some("{CAT}-{SEQ:4}".to_string()),
                    active: true,
                },
            )
            .await
            .unwrap();

        let model = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: cat.id.clone(),
                    brand_id: None,
                    name: "Cabo XLR 10m".to_string(),
                    model_code: Some("XLR10".to_string()),
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: true,
                    units_per_case: Some(50),
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: Some("XLR10".to_string()),
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();
        let model_id = model.model.id.clone();

        // 1. Lote de 500 unidades em uma única transação
        let batch_500 = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-lote-500".to_string(),
                    equipment_model_id: model_id.clone(),
                    warehouse_id: wh1.id.clone(),
                    quantity: 500,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: Some("Lote máximo de 500 cabos".to_string()),
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(batch_500.quantity, 500);

        let unit_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM equipment_unit WHERE batch_id = ?")
                .bind(&batch_500.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(unit_count, 500);

        let mov_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM stock_movement WHERE reference_id = ? AND movement_type = 'purchase_in' AND equipment_unit_id IS NOT NULL AND quantity = 1",
        )
        .bind(&batch_500.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            mov_count, 500,
            "Deve existir exatamente 1 movimento PurchaseIn por unidade com reference_id do lote"
        );

        let audit_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_log WHERE tenant_id = ? AND action = 'unit_batch:create' AND entity_id = ?",
        )
        .bind(&tenant_id)
        .bind(&batch_500.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            audit_count, 1,
            "Deve existir exatamente 1 auditoria por lote"
        );

        // 2. Invariantes de contêiner: depósito igual, unidade em apenas 1 contêiner, mover move conteúdo
        let wh2 = services
            .create_warehouse(
                &session,
                &CreateWarehouseInput {
                    name: "Depósito Evento".to_string(),
                    code: "DEP-EV".to_string(),
                    description: None,
                    address_line1: None,
                    address_line2: None,
                    city: None,
                    state: None,
                    postal_code: None,
                    is_default: Some(false),
                },
            )
            .await
            .unwrap();

        let cont_a = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Cabos A".to_string(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(10),
                    current_warehouse_id: wh1.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();
        let cont_b = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Cabos B".to_string(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(10),
                    current_warehouse_id: wh1.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();
        let cont_wh2 = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Depósito 2".to_string(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(10),
                    current_warehouse_id: wh2.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();

        let sample_units: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM equipment_unit WHERE batch_id = ? ORDER BY patrimony_tag ASC LIMIT 3",
        )
        .bind(&batch_500.id)
        .fetch_all(&pool)
        .await
        .unwrap();

        // Unidade no wh1 NÃO pode ser colocada em contêiner do wh2
        let wrong_wh_err = services
            .assign_unit_to_container(
                &session,
                &AssignUnitToContainerInput {
                    unit_id: sample_units[0].clone(),
                    container_id: Some(cont_wh2.id.clone()),
                },
            )
            .await;
        assert!(
            wrong_wh_err.is_err(),
            "Unidade não pode entrar em contêiner de outro depósito"
        );

        // Coloca u0 em cont_a e depois reatribui u0 para cont_b -> fica APENAS em cont_b
        services
            .assign_unit_to_container(
                &session,
                &AssignUnitToContainerInput {
                    unit_id: sample_units[0].clone(),
                    container_id: Some(cont_a.id.clone()),
                },
            )
            .await
            .unwrap();
        services
            .assign_unit_to_container(
                &session,
                &AssignUnitToContainerInput {
                    unit_id: sample_units[0].clone(),
                    container_id: Some(cont_b.id.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            services
                .list_container_units(&session, &cont_a.id)
                .await
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            services
                .list_container_units(&session, &cont_b.id)
                .await
                .unwrap()
                .len(),
            1
        );

        // Empacota u1 e u2 também em cont_b (3 unidades) e transfere cont_b para wh2
        for uid in &sample_units[1..] {
            services
                .assign_unit_to_container(
                    &session,
                    &AssignUnitToContainerInput {
                        unit_id: uid.clone(),
                        container_id: Some(cont_b.id.clone()),
                    },
                )
                .await
                .unwrap();
        }
        services
            .transfer_container(
                &session,
                &TransferContainerInput {
                    container_id: cont_b.id.clone(),
                    destination_warehouse_id: wh2.id.clone(),
                    reason: Some("Saída para show".to_string()),
                },
            )
            .await
            .unwrap();

        let transfer_movs: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM stock_movement WHERE reference_id = ? AND movement_type = 'transfer_out' AND equipment_unit_id IS NOT NULL AND quantity = 1",
        )
        .bind(&cont_b.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            transfer_movs, 3,
            "Mover contêiner deve gerar 1 movimento de transferência por unidade contida"
        );

        let b1 = services
            .get_stock_balance(&session, &wh1.id, &model_id)
            .await
            .unwrap();
        let b2 = services
            .get_stock_balance(&session, &wh2.id, &model_id)
            .await
            .unwrap();
        assert_eq!(b1.quantity_on_hand, 497);
        assert_eq!(b2.quantity_on_hand, 3);
    }

    #[tokio::test]
    async fn test_migration_0012_rebuilds_and_preserves_existing_inventory_data() {
        let db_path =
            std::env::temp_dir().join(format!("eventrent_mig0012_preserve_{}.db", Uuid::now_v7()));
        let db_url = format!("sqlite://{}?mode=rwc", db_path.display());
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect(&db_url)
            .await
            .expect("connect sqlite file");

        sqlx::query("PRAGMA foreign_keys = ON;")
            .execute(&pool)
            .await
            .expect("enable foreign_keys");

        // 1. Aplica migrações 0001..0011 em banco real em arquivo
        for mig in [
            include_str!("../migrations/0001_init_tenant_and_branding.sql"),
            include_str!("../migrations/0002_users_roles_and_audit.sql"),
            include_str!("../migrations/0003_branding_dark_logo_and_icon.sql"),
            include_str!("../migrations/0004_customers.sql"),
            include_str!("../migrations/0005_customers_rev.sql"),
            include_str!("../migrations/0006_suppliers.sql"),
            include_str!("../migrations/0007_venues_and_settings.sql"),
            include_str!("../migrations/0008_catalog.sql"),
            include_str!("../migrations/0009_media.sql"),
            include_str!("../migrations/0010_auth_epoch.sql"),
            include_str!("../migrations/0011_inventory.sql"),
        ] {
            sqlx::raw_sql(mig)
                .execute(&pool)
                .await
                .expect("apply 0001..0011");
        }

        let now = "2026-11-28T12:00:00Z";
        let tenant_id = "t_mig12";
        sqlx::query("INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at) VALUES (?, ?, 'Locadora Mig12', 'locadora-mig12', ?, ?)")
            .bind(tenant_id).bind(tenant_id).bind(now).bind(now)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO role (id, tenant_id, name, slug, is_system, created_at, updated_at) VALUES ('role_m12', ?, 'Proprietário', 'owner', 1, ?, ?)")
            .bind(tenant_id).bind(now).bind(now)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at) VALUES ('usr_m12', ?, 'Admin', 'admin@mig12.local', 'hash', 'role_m12', 1, ?, ?)")
            .bind(tenant_id).bind(now).bind(now)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO customer (id, tenant_id, person_type, name, document_type, active, is_customer, is_supplier, search_text, name_sort, created_at, updated_at) VALUES ('sup_m12', ?, 'legal', 'Fornecedor Luz LTDA', 'none', 1, 0, 1, 'fornecedor luz ltda', 'fornecedor luz ltda', ?, ?)")
            .bind(tenant_id).bind(now).bind(now)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO warehouse (id, tenant_id, name, code, is_default, active, created_at, updated_at, created_by) VALUES ('wh_m12', ?, 'Galpão Central', 'CENTRAL', 1, 1, ?, ?, 'usr_m12')")
            .bind(tenant_id).bind(now).bind(now)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO equipment_category (id, tenant_id, name, name_normalized, created_at, updated_at) VALUES ('cat_m12', ?, 'Iluminação', 'iluminacao', ?, ?)")
            .bind(tenant_id).bind(now).bind(now)
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO equipment_model (id, tenant_id, category_id, name, name_sort, search_text, control_mode, created_at, updated_at) VALUES ('mod_m12', ?, 'cat_m12', 'Par LED 18x12W', 'par led 18x12w', 'par led 18x12w', 'serialized', ?, ?)")
            .bind(tenant_id).bind(now).bind(now)
            .execute(&pool).await.unwrap();

        // 2. Insere 5 unidades em todos os 5 estados + 1 unidade excluída logicamente
        #[allow(clippy::type_complexity)]
        let unit_seeds: &[(
            &str,
            &str,
            Option<&str>,
            &str,
            &str,
            Option<&str>,
            Option<i64>,
            Option<&str>,
            i64,
            Option<&str>,
        )] = &[
            (
                "u_m12_1",
                "EQ000001",
                Some("SN-01"),
                "available",
                "new",
                Some("NF-01"),
                Some(50000),
                Some("sup_m12"),
                1,
                None,
            ),
            (
                "u_m12_2",
                "EQ000002",
                Some("SN-02"),
                "maintenance",
                "fair",
                Some("NF-01"),
                Some(50000),
                Some("sup_m12"),
                1,
                None,
            ),
            (
                "u_m12_3",
                "EQ000003",
                Some("SN-03"),
                "damaged",
                "damaged",
                Some("NF-02"),
                Some(48000),
                None,
                1,
                None,
            ),
            (
                "u_m12_4", "EQ000004", None, "lost", "good", None, None, None, 1, None,
            ),
            (
                "u_m12_5",
                "EQ000005",
                Some("SN-05"),
                "decommissioned",
                "poor",
                Some("NF-03"),
                Some(45000),
                None,
                0,
                None,
            ),
            (
                "u_m12_del",
                "EQ000006",
                None,
                "available",
                "good",
                None,
                None,
                None,
                0,
                Some("2026-11-28T13:00:00Z"),
            ),
        ];
        for (uid, tag, sn, status, cond, inv, cost, sup, active, del_at) in unit_seeds {
            sqlx::query(
                "INSERT INTO equipment_unit (
                    id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number,
                    status, physical_condition, notes, acquisition_date, warranty_expires_at,
                    acquisition_cost_cents, supplier_id, invoice_number, origin, return_by,
                    usage_hours, location_note, active, created_at, updated_at, deleted_at, created_by
                ) VALUES (?, ?, 'mod_m12', 'wh_m12', ?, ?, ?, ?, 'obs', '2026-01-10', '2027-01-10', ?, ?, ?, 'own', NULL, 12, 'Prateleira A', ?, ?, ?, ?, 'usr_m12')",
            )
            .bind(uid).bind(tenant_id).bind(tag).bind(sn).bind(status).bind(cond)
            .bind(cost).bind(sup).bind(inv).bind(active).bind(now).bind(now).bind(del_at)
            .execute(&pool).await.unwrap();
        }

        // 3. Insere movimentos de vários tipos e saldo em stock_balance
        #[allow(clippy::type_complexity)]
        let mov_seeds: &[(
            &str,
            &str,
            Option<&str>,
            Option<&str>,
            &str,
            Option<&str>,
            Option<&str>,
            &str,
        )] = &[
            (
                "mv_1",
                "u_m12_1",
                None,
                Some("wh_m12"),
                "purchase_in",
                None,
                Some("available"),
                "Compra inicial",
            ),
            (
                "mv_2",
                "u_m12_2",
                Some("wh_m12"),
                Some("wh_m12"),
                "status_change",
                Some("available"),
                Some("maintenance"),
                "Manutenção preventiva",
            ),
            (
                "mv_3",
                "u_m12_4",
                Some("wh_m12"),
                None,
                "loss_out",
                Some("available"),
                Some("lost"),
                "Extravio em evento",
            ),
            (
                "mv_4",
                "u_m12_3",
                None,
                Some("wh_m12"),
                "recovery_in",
                Some("lost"),
                Some("available"),
                "Recuperada",
            ),
            (
                "mv_5",
                "u_m12_5",
                Some("wh_m12"),
                None,
                "decommission_out",
                Some("damaged"),
                Some("decommissioned"),
                "Baixa definitiva",
            ),
        ];
        for (mid, uid, from_w, to_w, mtype, prev_s, new_s, reason) in mov_seeds {
            sqlx::query(
                "INSERT INTO stock_movement (
                    id, tenant_id, equipment_model_id, equipment_unit_id, from_warehouse_id, to_warehouse_id,
                    movement_type, quantity, previous_unit_status, new_unit_status, reason, reference_id,
                    performed_by_user_id, created_at
                ) VALUES (?, ?, 'mod_m12', ?, ?, ?, ?, 1, ?, ?, ?, NULL, 'usr_m12', ?)",
            )
            .bind(mid).bind(tenant_id).bind(uid).bind(from_w).bind(to_w).bind(mtype)
            .bind(prev_s).bind(new_s).bind(reason).bind(now)
            .execute(&pool).await.unwrap();
        }

        sqlx::query(
            "INSERT INTO stock_balance (id, tenant_id, warehouse_id, equipment_model_id, quantity_on_hand, quantity_maintenance, min_quantity, updated_at)
             VALUES ('sb_m12', ?, 'wh_m12', 'mod_m12', 3, 1, 2, ?)",
        )
        .bind(tenant_id).bind(now)
        .execute(&pool).await.unwrap();

        // 4. Captura snapshots completos de dados e sqlite_master (triggers + índices) ANTES da 0012
        let fetch_units_snapshot = |pool: &DbPool| {
            let pool = pool.clone();
            async move {
                let rows = sqlx::query(
                    "SELECT id, tenant_id, equipment_model_id, warehouse_id, patrimony_tag, serial_number,
                            status, physical_condition, notes, acquisition_date, warranty_expires_at,
                            acquisition_cost_cents, supplier_id, invoice_number, origin, return_by,
                            usage_hours, location_note, active, created_at, updated_at, deleted_at, created_by
                     FROM equipment_unit ORDER BY id ASC",
                )
                .fetch_all(&pool).await.unwrap();
                rows.into_iter()
                    .map(|r| {
                        (
                            r.get::<String, _>("id"),
                            r.get::<String, _>("tenant_id"),
                            r.get::<String, _>("patrimony_tag"),
                            r.get::<Option<String>, _>("serial_number"),
                            r.get::<String, _>("status"),
                            r.get::<String, _>("physical_condition"),
                            r.get::<Option<i64>, _>("acquisition_cost_cents"),
                            r.get::<Option<String>, _>("supplier_id"),
                            r.get::<Option<String>, _>("invoice_number"),
                            r.get::<i64, _>("usage_hours"),
                            r.get::<i64, _>("active"),
                            r.get::<Option<String>, _>("deleted_at"),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        };

        let fetch_movs_snapshot = |pool: &DbPool| {
            let pool = pool.clone();
            async move {
                let rows = sqlx::query(
                    "SELECT id, tenant_id, equipment_model_id, equipment_unit_id, from_warehouse_id, to_warehouse_id,
                            movement_type, quantity, previous_unit_status, new_unit_status, reason,
                            performed_by_user_id, created_at
                     FROM stock_movement ORDER BY id ASC",
                )
                .fetch_all(&pool).await.unwrap();
                rows.into_iter()
                    .map(|r| {
                        (
                            r.get::<String, _>("id"),
                            r.get::<Option<String>, _>("equipment_unit_id"),
                            r.get::<String, _>("movement_type"),
                            r.get::<i64, _>("quantity"),
                            r.get::<Option<String>, _>("previous_unit_status"),
                            r.get::<Option<String>, _>("new_unit_status"),
                            r.get::<String, _>("reason"),
                        )
                    })
                    .collect::<Vec<_>>()
            }
        };

        let units_before = fetch_units_snapshot(&pool).await;
        let movs_before = fetch_movs_snapshot(&pool).await;
        let bal_before: (String, i64, i64, i64) = sqlx::query_as(
            "SELECT id, quantity_on_hand, quantity_maintenance, min_quantity FROM stock_balance WHERE id = 'sb_m12'",
        )
        .fetch_one(&pool).await.unwrap();

        let schema_before: std::collections::BTreeSet<(String, String)> = sqlx::query_as::<_, (String, String)>(
            "SELECT type, name FROM sqlite_master WHERE type IN ('index', 'trigger') AND name NOT LIKE 'sqlite_autoindex_%'",
        )
        .fetch_all(&pool).await.unwrap().into_iter().collect();

        // 5. Aplica a migração 0012 no mesmo banco com dados reais
        sqlx::raw_sql(include_str!("../migrations/0012_labels_and_batches.sql"))
            .execute(&pool)
            .await
            .expect("apply 0012 with existing data");

        // 6. Verifica preservação integral de linhas, IDs e todas as colunas
        let units_after = fetch_units_snapshot(&pool).await;
        let movs_after = fetch_movs_snapshot(&pool).await;
        let bal_after: (String, i64, i64, i64) = sqlx::query_as(
            "SELECT id, quantity_on_hand, quantity_maintenance, min_quantity FROM stock_balance WHERE id = 'sb_m12'",
        )
        .fetch_one(&pool).await.unwrap();

        assert_eq!(
            units_before, units_after,
            "Todas as 6 unidades e colunas devem ser preservadas na 0012"
        );
        assert_eq!(
            movs_before, movs_after,
            "Todos os 5 movimentos e colunas devem ser preservados na 0012"
        );
        assert_eq!(
            bal_before, bal_after,
            "Saldo stock_balance deve permanecer intacto após a 0012"
        );

        let non_null_new_cols: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM equipment_unit WHERE batch_id IS NOT NULL OR container_id IS NOT NULL",
        )
        .fetch_one(&pool).await.unwrap();
        assert_eq!(non_null_new_cols, 0);

        // 7. PRAGMA foreign_key_check vazio e PRAGMA integrity_check = ok
        let fk_violations = sqlx::query("PRAGMA foreign_key_check;")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(
            fk_violations.is_empty(),
            "PRAGMA foreign_key_check deve retornar vazio"
        );

        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check;")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(integrity, "ok", "PRAGMA integrity_check deve retornar ok");

        // 8. Compara sqlite_master antes e depois: TODOS os índices e triggers pré-existentes sobreviveram
        let schema_after: std::collections::BTreeSet<(String, String)> = sqlx::query_as::<_, (String, String)>(
            "SELECT type, name FROM sqlite_master WHERE type IN ('index', 'trigger') AND name NOT LIKE 'sqlite_autoindex_%'",
        )
        .fetch_all(&pool).await.unwrap().into_iter().collect();

        let missing: Vec<_> = schema_before.difference(&schema_after).collect();
        assert!(
            missing.is_empty(),
            "Nenhum índice ou trigger existente antes da 0012 pode desaparecer: ausentes = {:?}",
            missing
        );

        // 9. Triggers append-only de stock_movement continuam abortando UPDATE e DELETE
        let upd_mov_err =
            sqlx::query("UPDATE stock_movement SET reason = 'adulterado' WHERE id = 'mv_1'")
                .execute(&pool)
                .await;
        assert!(
            upd_mov_err.is_err(),
            "trg_stock_movement_no_update deve continuar abortando UPDATE"
        );

        let del_mov_err = sqlx::query("DELETE FROM stock_movement WHERE id = 'mv_1'")
            .execute(&pool)
            .await;
        assert!(
            del_mov_err.is_err(),
            "trg_stock_movement_no_delete deve continuar abortando DELETE"
        );

        // 10. ON DELETE RESTRICT em FKs compostas impede apagar fornecedor ou unidade referenciada
        let del_sup_err = sqlx::query("DELETE FROM customer WHERE id = 'sup_m12'")
            .execute(&pool)
            .await;
        assert!(del_sup_err.is_err(), "FK composta equipment_unit(tenant_id, supplier_id) ON DELETE RESTRICT deve bloquear DELETE");

        let del_unit_err = sqlx::query("DELETE FROM equipment_unit WHERE id = 'u_m12_1'")
            .execute(&pool)
            .await;
        assert!(del_unit_err.is_err(), "FK composta stock_movement(tenant_id, equipment_unit_id) ON DELETE RESTRICT deve bloquear DELETE");

        pool.close().await;
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(db_path.with_extension("db-wal"));
        let _ = std::fs::remove_file(db_path.with_extension("db-shm"));
    }

    #[tokio::test]
    async fn test_r2_1_get_label_payloads_units_batch_containers_and_isolation() {
        use eventrent_core::{
            ContainerType, ControlMode, CreateCategoryInput, CreateEquipmentContainerInput,
            CreateEquipmentModelInput, CreateUnitBatchInput, GetLabelPayloadsInput,
            LabelEntityKind, PhysicalCondition, SessionInfo, UpdateBrandingInput,
            PERM_CATALOG_MANAGE, PERM_CATALOG_READ, PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_a = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_a).await;
        let wh_a = eventrent_core::ensure_default_inventory(&tenant_a, store.inventory.as_ref())
            .await
            .unwrap();

        // Atualiza branding público do Tenant A
        store
            .branding
            .save(
                &tenant_a,
                &UpdateBrandingInput {
                    company_name: "Luz & Som Locadora".into(),
                    primary_color: "#2563eb".into(),
                    secondary_color: "#1e293b".into(),
                    accent_color: "#f59e0b".into(),
                    logo_url: None,
                    logo_dark_url: None,
                    icon_url: None,
                },
            )
            .await
            .unwrap();

        let now = Utc::now().to_rfc3339();
        let user_a = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Owner A', 'a@r21.local', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_a).bind(&tenant_a).bind(&tenant_a).bind(&now).bind(&now)
        .execute(&pool).await.unwrap();

        let sess_a = SessionInfo {
            user_id: user_a,
            tenant_id: tenant_a.clone(),
            name: "Owner A".into(),
            email: "a@r21.local".into(),
            role_id: "role_a".into(),
            role_name: "Proprietário".into(),
            role_slug: "owner".into(),
            permissions: vec![
                PERM_CATALOG_READ.into(),
                PERM_CATALOG_MANAGE.into(),
                PERM_INVENTORY_READ.into(),
                PERM_INVENTORY_MANAGE.into(),
                "finance:read".into(),
                "finance:manage".into(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        // Tenant B isolado
        let tenant_b = Uuid::now_v7().to_string();
        sqlx::query("INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at) VALUES (?, ?, 'Locadora B', 'locadora-b-r21', ?, ?)")
            .bind(&tenant_b).bind(&tenant_b).bind(&now).bind(&now)
            .execute(&pool).await.unwrap();
        let sess_b = SessionInfo {
            user_id: Uuid::now_v7().to_string(),
            tenant_id: tenant_b.clone(),
            name: "Owner B".into(),
            email: "b@r21.local".into(),
            role_id: "role_b".into(),
            role_name: "Proprietário".into(),
            role_slug: "owner".into(),
            permissions: vec![PERM_INVENTORY_READ.into()],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let services = CoreServices::new(store.clone());

        let cat_a = services
            .create_category(
                &sess_a,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Iluminação".into(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("ILUM".into()),
                    label_pattern: Some("{CAT}-{SEQ:4}".into()),
                    active: true,
                },
            )
            .await
            .unwrap();

        let mod_a = services
            .create_equipment_model(
                &sess_a,
                &CreateEquipmentModelInput {
                    category_id: cat_a.id.clone(),
                    brand_id: None,
                    name: "Par LED 18x12W".into(),
                    model_code: Some("PLI-1812".into()),
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: true,
                    units_per_case: Some(10),
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: Some("PLI".into()),
                    label_pattern: Some("{MODELO}-{SEQ:4}".into()),
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        let batch = services
            .create_unit_batch(
                &sess_a,
                &CreateUnitBatchInput {
                    request_id: Uuid::now_v7().to_string(),
                    equipment_model_id: mod_a.model.id.clone(),
                    warehouse_id: wh_a.id.clone(),
                    quantity: 3,
                    total_cost_cents: Some(300_000),
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: Some("NF-900".into()),
                    acquisition_date: Some("2026-11-28".into()),
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: Some(vec![
                        "SN-A1".into(),
                        "SN-A2".into(),
                        "SN-A3".into(),
                    ]),
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();

        let container = services
            .create_container(
                &sess_a,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Par LED #1".into(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(10),
                    current_warehouse_id: wh_a.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();

        // 1. Consulta por batch_id + container_ids
        let payloads = services
            .get_label_payloads(
                &sess_a,
                &GetLabelPayloadsInput {
                    unit_ids: None,
                    batch_id: Some(batch.id.clone()),
                    container_ids: Some(vec![container.id.clone()]),
                },
            )
            .await
            .unwrap();

        assert_eq!(payloads.len(), 4);
        assert_eq!(payloads[0].kind, LabelEntityKind::Unit);
        assert_eq!(payloads[0].patrimony_tag, "PLI-0001");
        assert_eq!(payloads[0].model_name, "Par LED 18x12W");
        assert_eq!(payloads[0].category_name.as_deref(), Some("Iluminação"));
        assert_eq!(payloads[0].serial_number.as_deref(), Some("SN-A1"));
        assert_eq!(payloads[0].company_name, "Luz & Som Locadora");
        assert_eq!(payloads[0].qr_text, "ER1:PLI-0001");

        assert_eq!(payloads[3].kind, LabelEntityKind::Container);
        assert_eq!(payloads[3].patrimony_tag, container.code);
        assert_eq!(payloads[3].model_name, "Case Par LED #1");
        assert_eq!(payloads[3].category_name.as_deref(), Some("Flight Case"));
        assert_eq!(payloads[3].qr_text, format!("ER1:{}", container.code));

        // 2. Consulta por unit_ids específicos (com deduplicação)
        let uid0 = payloads[0].entity_id.clone();
        let single = services
            .get_label_payloads(
                &sess_a,
                &GetLabelPayloadsInput {
                    unit_ids: Some(vec![uid0.clone(), uid0.clone()]),
                    batch_id: None,
                    container_ids: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].entity_id, uid0);

        // 3. Isolamento multi-tenant: Tenant B não pode ler payloads de unidades, lote ou contêiner do Tenant A
        let cross_unit = services
            .get_label_payloads(
                &sess_b,
                &GetLabelPayloadsInput {
                    unit_ids: Some(vec![uid0]),
                    batch_id: None,
                    container_ids: None,
                },
            )
            .await;
        assert!(matches!(cross_unit, Err(CoreError::NotFound(_))));

        let cross_batch = services
            .get_label_payloads(
                &sess_b,
                &GetLabelPayloadsInput {
                    unit_ids: None,
                    batch_id: Some(batch.id),
                    container_ids: None,
                },
            )
            .await;
        assert!(matches!(cross_batch, Err(CoreError::NotFound(_))));

        let cross_container = services
            .get_label_payloads(
                &sess_b,
                &GetLabelPayloadsInput {
                    unit_ids: None,
                    batch_id: None,
                    container_ids: Some(vec![container.id]),
                },
            )
            .await;
        assert!(matches!(cross_container, Err(CoreError::NotFound(_))));
    }

    #[tokio::test]
    async fn test_r2_2_label_settings_hierarchy_preview_concurrency_and_rbac() {
        use eventrent_core::{
            ControlMode, CreateCategoryInput, CreateEquipmentModelInput, PreviewNextLabelCodeInput,
            SessionInfo, UpdateLabelSettingsInput, PERM_CATALOG_MANAGE, PERM_CATALOG_READ,
            PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ, PERM_SETTINGS_MANAGE, PERM_SETTINGS_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let _wh = eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        let now = Utc::now().to_rfc3339();
        let user_id = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Admin R22', 'admin@r22.local', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_id).bind(&tenant_id).bind(&tenant_id).bind(&now).bind(&now)
        .execute(&pool).await.unwrap();

        let admin_session = SessionInfo {
            user_id: user_id.clone(),
            tenant_id: tenant_id.clone(),
            name: "Admin R22".into(),
            email: "admin@r22.local".into(),
            role_id: "role_owner".into(),
            role_name: "Proprietário".into(),
            role_slug: "owner".into(),
            permissions: vec![
                PERM_SETTINGS_READ.into(),
                PERM_SETTINGS_MANAGE.into(),
                PERM_CATALOG_READ.into(),
                PERM_CATALOG_MANAGE.into(),
                PERM_INVENTORY_READ.into(),
                PERM_INVENTORY_MANAGE.into(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let readonly_session = SessionInfo {
            permissions: vec![PERM_SETTINGS_READ.into(), PERM_INVENTORY_READ.into()],
            ..admin_session.clone()
        };

        let services = CoreServices::new(store.clone());

        // 1. Padrão inicial em memória antes de salvar: {PREFIXO}{SEQ:6} + EQ -> EQ000001
        let initial = services
            .get_label_settings(&readonly_session)
            .await
            .unwrap();
        assert_eq!(initial.default_pattern, "{PREFIXO}{SEQ:6}");
        assert_eq!(initial.default_prefix, "EQ");
        assert!(initial.updated_at.is_none());

        let prev_default = services
            .preview_next_label_code(&readonly_session, &PreviewNextLabelCodeInput::default())
            .await
            .unwrap();
        assert_eq!(prev_default.next_code, "EQ000001");
        assert_eq!(prev_default.next_sequence, 1);

        // 2. RBAC: usuário sem settings:manage não pode atualizar
        let forbidden = services
            .update_label_settings(
                &readonly_session,
                &UpdateLabelSettingsInput {
                    expected_updated_at: None,
                    default_pattern: "{PREFIXO}-{SEQ:4}".into(),
                    default_prefix: "EVR".into(),
                },
            )
            .await;
        assert!(matches!(forbidden, Err(CoreError::Forbidden(_))));

        // 3. Atualização válida grava em tenant_setting e registra audit_log
        let saved = services
            .update_label_settings(
                &admin_session,
                &UpdateLabelSettingsInput {
                    expected_updated_at: None,
                    default_pattern: "{PREFIXO}-{SEQ:4}".into(),
                    default_prefix: "EVR".into(),
                },
            )
            .await
            .unwrap();
        assert_eq!(saved.default_pattern, "{PREFIXO}-{SEQ:4}");
        assert_eq!(saved.default_prefix, "EVR");
        assert!(saved.updated_at.is_some());

        let audit_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_log WHERE tenant_id = ? AND action = 'settings:update_labels'",
        )
        .bind(&tenant_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audit_count, 1);

        // 4. Concorrência otimista: expected_updated_at divergente retorna Conflict
        let conflict = services
            .update_label_settings(
                &admin_session,
                &UpdateLabelSettingsInput {
                    expected_updated_at: Some("2020-01-01T00:00:00Z".into()),
                    default_pattern: "{PREFIXO}{SEQ:6}".into(),
                    default_prefix: "EQ".into(),
                },
            )
            .await;
        assert!(matches!(conflict, Err(CoreError::Conflict(_))));

        // 5. Erro claro quando padrão usa {CAT} ou {MODELO} sem label_code definido
        let missing_cat = services
            .preview_next_label_code(
                &admin_session,
                &PreviewNextLabelCodeInput {
                    pattern: Some("{CAT}-{SEQ:4}".into()),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(missing_cat, Err(CoreError::Validation(_))));

        let missing_mod = services
            .preview_next_label_code(
                &admin_session,
                &PreviewNextLabelCodeInput {
                    pattern: Some("{MODELO}-{SEQ:4}".into()),
                    ..Default::default()
                },
            )
            .await;
        assert!(matches!(missing_mod, Err(CoreError::Validation(_))));

        // 6. Hierarquia completa: empresa (EVR-0001) -> categoria (ILUM-0001) -> subcategoria herda ILUM-0001 -> modelo (PLI-0001)
        let cat_root = services
            .create_category(
                &admin_session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Iluminação".into(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("ILUM".into()),
                    label_pattern: Some("{CAT}-{SEQ:4}".into()),
                    active: true,
                },
            )
            .await
            .unwrap();

        let cat_child = services
            .create_category(
                &admin_session,
                &CreateCategoryInput {
                    parent_id: Some(cat_root.id.clone()),
                    name: "Refletores LED".into(),
                    description: None,
                    sort_order: 1,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                },
            )
            .await
            .unwrap();

        // Subcategoria sem padrão/código próprio herda do pai: ILUM-0001
        let prev_cat = services
            .preview_next_label_code(
                &admin_session,
                &PreviewNextLabelCodeInput {
                    category_id: Some(cat_child.id.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(prev_cat.next_code, "ILUM-0001");
        assert_eq!(prev_cat.counter_key, "ILUM");

        // Modelo com padrão próprio {MODELO}-{SEQ:4} e label_code PLI -> PLI-0001
        let model = services
            .create_equipment_model(
                &admin_session,
                &CreateEquipmentModelInput {
                    category_id: cat_child.id.clone(),
                    brand_id: None,
                    name: "Par LED 18x12W".into(),
                    model_code: None,
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: true,
                    units_per_case: Some(10),
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: Some("PLI".into()),
                    label_pattern: Some("{MODELO}-{SEQ:4}".into()),
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        let prev_mod = services
            .preview_next_label_code(
                &admin_session,
                &PreviewNextLabelCodeInput {
                    model_id: Some(model.model.id.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(prev_mod.next_code, "PLI-0001");
        assert_eq!(prev_mod.counter_key, "PLI");

        // Preview NUNCA reserva nem avança o contador
        assert_eq!(
            store
                .inventory
                .peek_patrimony_counter(&tenant_id, "PLI")
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .inventory
                .peek_patrimony_counter(&tenant_id, "ILUM")
                .await
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn test_r2_3_batch_100_units_distributed_in_10_cases_single_tx_and_existing_cases() {
        use eventrent_core::{
            ContainerType, ControlMode, CreateCategoryInput, CreateEquipmentContainerInput,
            CreateEquipmentModelInput, CreateUnitBatchInput, DistributeBatchIntoCasesInput,
            EquipmentUnitFilter, PhysicalCondition, PreviewBatchUnitsInput, SessionInfo,
            PERM_CATALOG_MANAGE, PERM_CATALOG_READ, PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_id = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_id).await;
        let wh = eventrent_core::ensure_default_inventory(&tenant_id, store.inventory.as_ref())
            .await
            .unwrap();

        let now = Utc::now().to_rfc3339();
        let user_id = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Admin R23', 'admin@r23.local', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_id).bind(&tenant_id).bind(&tenant_id).bind(&now).bind(&now)
        .execute(&pool).await.unwrap();

        let session = SessionInfo {
            user_id,
            tenant_id: tenant_id.clone(),
            name: "Admin R23".into(),
            email: "admin@r23.local".into(),
            role_id: "role_owner".into(),
            role_name: "Proprietário".into(),
            role_slug: "owner".into(),
            permissions: vec![
                PERM_CATALOG_READ.into(),
                PERM_CATALOG_MANAGE.into(),
                PERM_INVENTORY_READ.into(),
                PERM_INVENTORY_MANAGE.into(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let services = CoreServices::new(store.clone());

        let cat = services
            .create_category(
                &session,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Iluminação".into(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("ILUM".into()),
                    label_pattern: Some("{CAT}-{SEQ:4}".into()),
                    active: true,
                },
            )
            .await
            .unwrap();

        let model = services
            .create_equipment_model(
                &session,
                &CreateEquipmentModelInput {
                    category_id: cat.id.clone(),
                    brand_id: None,
                    name: "Par LED 18x12W".into(),
                    model_code: Some("PLI".into()),
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: true,
                    units_per_case: Some(10),
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: Some("PLI".into()),
                    label_pattern: Some("{MODELO}-{SEQ:4}".into()),
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();

        // 1. Pré-visualização de 100 unidades com 10 por case -> "PLI-0001 a PLI-0100 em CASE-0001 a CASE-0010"
        let preview = services
            .preview_batch_units(
                &session,
                &PreviewBatchUnitsInput {
                    equipment_model_id: model.model.id.clone(),
                    quantity: 100,
                    custom_label_pattern: None,
                    units_per_case: Some(10),
                },
            )
            .await
            .unwrap();
        let cp = preview
            .container_preview
            .expect("container_preview presente");
        assert_eq!(cp.cases_count, 10);
        assert_eq!(cp.first_code, "CASE-0001");
        assert_eq!(cp.last_code, "CASE-0010");
        assert_eq!(cp.summary, "PLI-0001 a PLI-0100 em CASE-0001 a CASE-0010");

        // 2. Cria lote de 100 unidades distribuídas em 10 cases NA MESMA TRANSAÇÃO
        let batch = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-r23-100-in-10".into(),
                    equipment_model_id: model.model.id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 100,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: Some("2026-12-01".into()),
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: Some(DistributeBatchIntoCasesInput {
                        units_per_case: Some(10),
                        container_type: Some(ContainerType::FlightCase),
                        name_prefix: Some("Case Par LED".into()),
                        existing_container_ids: None,
                    }),
                },
            )
            .await
            .unwrap();

        assert_eq!(batch.created_container_ids.len(), 10);

        let units = store
            .inventory
            .list_units(
                &tenant_id,
                &EquipmentUnitFilter {
                    batch_id: Some(batch.id.clone()),
                    limit: Some(500),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(units.len(), 100);
        assert_eq!(units[0].patrimony_tag, "PLI-0001");
        assert_eq!(units[99].patrimony_tag, "PLI-0100");

        // Verifica distribuição exata em ordem de etiqueta (10 em cada case CASE-0001..CASE-0010)
        for (case_idx, cid) in batch.created_container_ids.iter().enumerate() {
            let cont = store
                .inventory
                .find_container_by_id(&tenant_id, cid)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(cont.code, format!("CASE-{:04}", case_idx + 1));
            for offset in 0..10 {
                let u = &units[case_idx * 10 + offset];
                assert_eq!(
                    u.container_id.as_deref(),
                    Some(cid.as_str()),
                    "Unidade {} deve pertencer ao {}",
                    u.patrimony_tag,
                    cont.code
                );
            }
        }

        // 3. Idempotência: repetir o mesmo request_id devolve os mesmos 10 created_container_ids sem duplicar cases
        let replay = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-r23-100-in-10".into(),
                    equipment_model_id: model.model.id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 100,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: Some("2026-12-01".into()),
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: Some(DistributeBatchIntoCasesInput {
                        units_per_case: Some(10),
                        container_type: Some(ContainerType::FlightCase),
                        name_prefix: Some("Case Par LED".into()),
                        existing_container_ids: None,
                    }),
                },
            )
            .await
            .unwrap();
        assert_eq!(replay.id, batch.id);
        assert_eq!(replay.created_container_ids, batch.created_container_ids);

        // 4. Distribuição em cases existentes no mesmo depósito
        let ex1 = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Existente A".into(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(3),
                    current_warehouse_id: wh.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();
        let ex2 = services
            .create_container(
                &session,
                &CreateEquipmentContainerInput {
                    code: None,
                    name: "Case Existente B".into(),
                    container_type: ContainerType::FlightCase,
                    capacity: Some(3),
                    current_warehouse_id: wh.id.clone(),
                    notes: None,
                },
            )
            .await
            .unwrap();

        let batch2 = services
            .create_unit_batch(
                &session,
                &CreateUnitBatchInput {
                    request_id: "req-r23-existing-cases".into(),
                    equipment_model_id: model.model.id.clone(),
                    warehouse_id: wh.id.clone(),
                    quantity: 5,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: Some(DistributeBatchIntoCasesInput {
                        units_per_case: None,
                        container_type: None,
                        name_prefix: None,
                        existing_container_ids: Some(vec![ex1.id.clone(), ex2.id.clone()]),
                    }),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            batch2.created_container_ids,
            vec![ex1.id.clone(), ex2.id.clone()]
        );
        assert_eq!(
            store
                .inventory
                .count_container_units(&tenant_id, &ex1.id)
                .await
                .unwrap(),
            3
        );
        assert_eq!(
            store
                .inventory
                .count_container_units(&tenant_id, &ex2.id)
                .await
                .unwrap(),
            2
        );
    }

    #[tokio::test]
    async fn test_r3_rev2_print_log_validates_tenant_units_unique_and_exact_count() {
        use eventrent_core::{
            ControlMode, CreateCategoryInput, CreateEquipmentModelInput, CreateUnitBatchInput,
            EquipmentUnitFilter, PhysicalCondition, RecordLabelPrintLogInput, SessionInfo,
            PERM_CATALOG_MANAGE, PERM_CATALOG_READ, PERM_INVENTORY_MANAGE, PERM_INVENTORY_READ,
        };

        let pool = init_memory_db().await.unwrap();
        let store = SqliteStore::new(pool.clone()).into_bundle();
        let tenant_a = ensure_default_tenant(store.tenants.as_ref(), store.branding.as_ref())
            .await
            .unwrap();
        contract_system_roles(&store, &tenant_a).await;
        let wh_a = eventrent_core::ensure_default_inventory(&tenant_a, store.inventory.as_ref())
            .await
            .unwrap();

        let now = Utc::now().to_rfc3339();
        let user_a = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Admin A', 'a@r3rev2.local', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_a).bind(&tenant_a).bind(&tenant_a).bind(&now).bind(&now)
        .execute(&pool).await.unwrap();

        let sess_a = SessionInfo {
            user_id: user_a,
            tenant_id: tenant_a.clone(),
            name: "Admin A".into(),
            email: "a@r3rev2.local".into(),
            role_id: "role_a".into(),
            role_name: "Proprietário".into(),
            role_slug: "owner".into(),
            permissions: vec![
                PERM_CATALOG_READ.into(),
                PERM_CATALOG_MANAGE.into(),
                PERM_INVENTORY_READ.into(),
                PERM_INVENTORY_MANAGE.into(),
            ],
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        // Cria Tenant B com uma unidade própria
        let tenant_b = Uuid::now_v7().to_string();
        sqlx::query("INSERT INTO tenant (id, tenant_id, name, slug, created_at, updated_at) VALUES (?, ?, 'Tenant B', 'tenant-b-r3rev2', ?, ?)")
            .bind(&tenant_b).bind(&tenant_b).bind(&now).bind(&now)
            .execute(&pool).await.unwrap();
        contract_system_roles(&store, &tenant_b).await;
        let wh_b = eventrent_core::ensure_default_inventory(&tenant_b, store.inventory.as_ref())
            .await
            .unwrap();
        let user_b = Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO app_user (id, tenant_id, name, email, password_hash, role_id, active, created_at, updated_at)
             VALUES (?, ?, 'Admin B', 'b@r3rev2.local', 'hash', (SELECT id FROM role WHERE tenant_id = ? AND slug = 'owner'), 1, ?, ?)",
        )
        .bind(&user_b).bind(&tenant_b).bind(&tenant_b).bind(&now).bind(&now)
        .execute(&pool).await.unwrap();
        let sess_b = SessionInfo {
            user_id: user_b,
            tenant_id: tenant_b.clone(),
            name: "Admin B".into(),
            email: "b@r3rev2.local".into(),
            role_id: "role_b".into(),
            role_name: "Proprietário".into(),
            role_slug: "owner".into(),
            permissions: sess_a.permissions.clone(),
            authenticated_at: now.clone(),
            last_activity_at: now.clone(),
            inactivity_timeout_minutes: 60,
            auth_epoch: 1,
        };

        let services = CoreServices::new(store.clone());

        let cat_a = services
            .create_category(
                &sess_a,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Som".into(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("SOM".into()),
                    label_pattern: Some("{CAT}-{SEQ:4}".into()),
                    active: true,
                },
            )
            .await
            .unwrap();
        let mod_a = services
            .create_equipment_model(
                &sess_a,
                &CreateEquipmentModelInput {
                    category_id: cat_a.id.clone(),
                    brand_id: None,
                    name: "Caixa Ativa".into(),
                    model_code: None,
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();
        let batch_a = services
            .create_unit_batch(
                &sess_a,
                &CreateUnitBatchInput {
                    request_id: "req-r3rev2-a".into(),
                    equipment_model_id: mod_a.model.id.clone(),
                    warehouse_id: wh_a.id.clone(),
                    quantity: 2,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();
        let units_a = store
            .inventory
            .list_units(
                &tenant_a,
                &EquipmentUnitFilter {
                    batch_id: Some(batch_a.id.clone()),
                    limit: Some(10),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let cat_b = services
            .create_category(
                &sess_b,
                &CreateCategoryInput {
                    parent_id: None,
                    name: "Som B".into(),
                    description: None,
                    sort_order: 1,
                    label_code: Some("SOMB".into()),
                    label_pattern: Some("{CAT}-{SEQ:4}".into()),
                    active: true,
                },
            )
            .await
            .unwrap();
        let mod_b = services
            .create_equipment_model(
                &sess_b,
                &CreateEquipmentModelInput {
                    category_id: cat_b.id.clone(),
                    brand_id: None,
                    name: "Caixa B".into(),
                    model_code: None,
                    sku: None,
                    ean: None,
                    ncm: None,
                    description: None,
                    control_mode: ControlMode::Serialized,
                    weight_kg: None,
                    length_cm: None,
                    width_cm: None,
                    height_cm: None,
                    power_watts: None,
                    voltage: None,
                    amperage: None,
                    requires_case: false,
                    units_per_case: None,
                    daily_rate_cents: None,
                    replacement_value_cents: None,
                    cost_price_cents: None,
                    label_code: None,
                    label_pattern: None,
                    active: true,
                    attribute_values: vec![],
                },
            )
            .await
            .unwrap();
        let batch_b = services
            .create_unit_batch(
                &sess_b,
                &CreateUnitBatchInput {
                    request_id: "req-r3rev2-b".into(),
                    equipment_model_id: mod_b.model.id.clone(),
                    warehouse_id: wh_b.id.clone(),
                    quantity: 1,
                    total_cost_cents: None,
                    cost_price_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    notes: None,
                    physical_condition: Some(PhysicalCondition::New),
                    initial_serial_numbers: None,
                    custom_label_pattern: None,
                    container_id: None,
                    distribute_into_cases: None,
                },
            )
            .await
            .unwrap();
        let unit_b = store
            .inventory
            .list_units(
                &tenant_b,
                &EquipmentUnitFilter {
                    batch_id: Some(batch_b.id.clone()),
                    limit: Some(10),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .pop()
            .unwrap();

        // 1. Rejeita lista vazia
        assert!(matches!(
            services
                .record_label_print_log(
                    &sess_a,
                    &RecordLabelPrintLogInput {
                        template_id: None,
                        unit_ids: vec![],
                        batch_id: None,
                        reprint_of: None,
                        total_printed: 1,
                    },
                )
                .await,
            Err(CoreError::Validation(_))
        ));

        // 2. Rejeita unit_ids.len() != total_printed
        assert!(matches!(
            services
                .record_label_print_log(
                    &sess_a,
                    &RecordLabelPrintLogInput {
                        template_id: None,
                        unit_ids: vec![units_a[0].id.clone()],
                        batch_id: None,
                        reprint_of: None,
                        total_printed: 2,
                    },
                )
                .await,
            Err(CoreError::Validation(_))
        ));

        // 3. Rejeita duplicatas
        assert!(matches!(
            services
                .record_label_print_log(
                    &sess_a,
                    &RecordLabelPrintLogInput {
                        template_id: None,
                        unit_ids: vec![units_a[0].id.clone(), units_a[0].id.clone()],
                        batch_id: None,
                        reprint_of: None,
                        total_printed: 2,
                    },
                )
                .await,
            Err(CoreError::Validation(_))
        ));

        // 4. Rejeita ID inexistente
        assert!(matches!(
            services
                .record_label_print_log(
                    &sess_a,
                    &RecordLabelPrintLogInput {
                        template_id: None,
                        unit_ids: vec![units_a[0].id.clone(), "nao-existe-123".into()],
                        batch_id: None,
                        reprint_of: None,
                        total_printed: 2,
                    },
                )
                .await,
            Err(CoreError::Validation(_))
        ));

        // 5. Rejeita ID pertencente a outro tenant (isolamento multi-tenant)
        assert!(matches!(
            services
                .record_label_print_log(
                    &sess_a,
                    &RecordLabelPrintLogInput {
                        template_id: None,
                        unit_ids: vec![units_a[0].id.clone(), unit_b.id.clone()],
                        batch_id: None,
                        reprint_of: None,
                        total_printed: 2,
                    },
                )
                .await,
            Err(CoreError::Validation(_))
        ));

        // 6. Aceita IDs válidos, únicos e do mesmo tenant com total_printed == len
        let ok_log = services
            .record_label_print_log(
                &sess_a,
                &RecordLabelPrintLogInput {
                    template_id: None,
                    unit_ids: vec![units_a[0].id.clone(), units_a[1].id.clone()],
                    batch_id: Some(batch_a.id.clone()),
                    reprint_of: None,
                    total_printed: 2,
                },
            )
            .await
            .unwrap();
        assert_eq!(ok_log.total_printed, 2);
        let parsed: Vec<String> = serde_json::from_str(&ok_log.unit_ids_json).unwrap();
        assert_eq!(parsed, vec![units_a[0].id.clone(), units_a[1].id.clone()]);
    }
}
