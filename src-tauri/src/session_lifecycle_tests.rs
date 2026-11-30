use crate::{AppConfig, AppState};
use chrono::Utc;
use eventrent_core::{
    ensure_default_tenant, CoreError, CoreServices, CreateUserInput, InitialSetupInput, LoginInput,
    LoginPolicy, OperationMode, ResetPasswordInput, Role,
};
use eventrent_store_sqlite::{init_db, SqliteStore};
use std::path::PathBuf;
use std::sync::Mutex;
use uuid::Uuid;

pub(crate) struct TempDirGuard(pub(crate) PathBuf);

impl TempDirGuard {
    #[allow(dead_code)]
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) async fn setup_real_app_state() -> (
    AppState,
    TempDirGuard,
    String,
    eventrent_core::SessionInfo,
    PathBuf,
) {
    let temp_dir = std::env::temp_dir().join(format!("eventrent_appstate_s3_{}", Uuid::now_v7()));
    std::fs::create_dir_all(&temp_dir).expect("Falha ao criar diretório temporário para teste");

    let db_path = temp_dir.join("eventrent_test.db");
    let pool = init_db(&db_path)
        .await
        .expect("Falha ao inicializar SQLite em arquivo temporário");

    let stores = SqliteStore::new(pool.clone()).into_bundle();
    let tenant_id = ensure_default_tenant(stores.tenants.as_ref(), stores.branding.as_ref())
        .await
        .expect("Falha ao inicializar tenant padrão");

    let services = CoreServices::new(stores);

    let setup = services
        .complete_initial_setup(
            &tenant_id,
            &InitialSetupInput {
                company_name: "Locadora Real AppState".to_string(),
                owner_name: "Proprietário Real".to_string(),
                owner_email: "owner@real.local".to_string(),
                owner_password: "SenhaForteOwner123!".to_string(),
                mode: OperationMode::Local,
            },
            30,
        )
        .await
        .expect("Falha no setup inicial");

    let config_path = temp_dir.join("config.json");
    let _ = std::fs::write(&config_path, "{}");
    let media_dir = temp_dir.join("media");
    std::fs::create_dir_all(&media_dir).expect("Falha ao criar pasta de mídia");
    let temp_media_dir = temp_dir.join("temp-media");
    std::fs::create_dir_all(&temp_media_dir).expect("Falha ao criar pasta de mídia temporária");

    let backup_service = eventrent_backup_fs::BackupFsService::new(
        temp_dir.clone(),
        db_path.clone(),
        temp_dir.join("media"),
        config_path.clone(),
    );

    let app_state = AppState {
        services,
        default_tenant_id: tenant_id.clone(),
        config_path,
        temp_media_dir,
        backup_service,
        db_pool: pool,
        app_version: "0.1.0".to_string(),
        config: Mutex::new(AppConfig::default()),
        session: Mutex::new(Some(setup.session.clone())),
    };

    (
        app_state,
        TempDirGuard(temp_dir),
        tenant_id,
        setup.session,
        db_path,
    )
}

#[tokio::test]
async fn test_appstate_deactivating_user_makes_next_command_unauthorized_and_clears_session() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Obtém papel Técnico
    let tech_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");

    let tech_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "João Técnico".to_string(),
                email: "joao@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
                role_id: tech_role.id.clone(),
            },
        )
        .await
        .unwrap();

    // 2. Técnico faz login e sua sessão é configurada no AppState
    let tech_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "joao@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    app_state.set_session(Some(tech_session.clone()));

    // 3. Primeiro comando protegido com usuário ativo é autorizado
    let verified = app_state.require_session().await;
    assert!(
        verified.is_ok(),
        "Usuário ativo deve passar na guarda de sessão"
    );

    // 4. Proprietário desativa o usuário Técnico no banco
    app_state
        .services
        .set_user_active(&owner_session, &tech_user.id, false)
        .await
        .unwrap();

    // 5. O PRÓXIMO comando protegido no AppState falha com Unauthorized
    let next_command_result = app_state.require_session().await;
    assert!(
        next_command_result.is_err(),
        "Próximo comando protegido DEVE ser negado após desativação"
    );
    let err_msg = next_command_result.unwrap_err();
    assert!(
        err_msg.contains("inativa") || err_msg.contains("desativada"),
        "Mensagem de erro deve indicar conta inativa/desativada: {err_msg}"
    );

    // 6. A sessão no AppState é encerrada (fail-closed imediato)
    assert!(
        app_state.get_session_without_touch().is_none(),
        "Sessão no AppState DEVE ser limpa imediatamente"
    );
}

#[tokio::test]
async fn test_appstate_changing_role_permissions_updates_session_permissions_immediately_and_denies_command(
) {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Cria papel customizado com permissão "catalog:read" e "catalog:manage"
    let custom_role = app_state
        .services
        .stores
        .roles
        .create(
            &Role {
                id: "role-operator-perm".to_string(),
                tenant_id: tenant_id.clone(),
                name: "Operador de Catálogo".to_string(),
                slug: "op_cat".to_string(),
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

    let _user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Operador Silva".to_string(),
                email: "silva@real.local".to_string(),
                password: "SenhaValida123!".to_string(),
                role_id: custom_role.id.clone(),
            },
        )
        .await
        .unwrap();

    // 2. Operador faz login com ambas as permissões
    let session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "silva@real.local".to_string(),
                password: "SenhaValida123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    assert!(session.has_permission("catalog:manage"));
    app_state.set_session(Some(session));

    // 3. Execução inicial do comando protegido: permitido
    let active_session = app_state.require_session().await.unwrap();
    assert!(
        app_state
            .services
            .check_session_and_permission(&active_session, "catalog:manage")
            .is_ok(),
        "Operador deve ter permissão catalog:manage inicialmente"
    );

    // 4. Administrador atualiza o perfil (remove 'catalog:manage' da role no banco)
    app_state
        .services
        .stores
        .roles
        .set_permissions(
            &tenant_id,
            &custom_role.id,
            &["catalog:read".to_string()],
            &Utc::now().to_rfc3339(),
        )
        .await
        .unwrap();

    // 5. No PRÓXIMO comando protegido, a sessão recarrega as permissões na hora
    let revalidated_session = app_state
        .require_session()
        .await
        .expect("Sessão continua autenticada");

    assert!(
        revalidated_session.has_permission("catalog:read"),
        "catalog:read ainda deve existir"
    );
    assert!(
        !revalidated_session.has_permission("catalog:manage"),
        "catalog:manage NÃO deve mais existir após atualização de perfil"
    );

    // 6. O comando antes permitido passa a ser negado com Forbidden
    let permission_check = app_state
        .services
        .check_session_and_permission(&revalidated_session, "catalog:manage");

    assert!(
        matches!(permission_check, Err(CoreError::Forbidden(_))),
        "Comando exigindo catalog:manage DEVE ser negado com Forbidden na hora"
    );
}

#[tokio::test]
async fn test_appstate_resetting_password_invalidates_session() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Cria usuário
    let role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");

    let user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Maria Luz".to_string(),
                email: "maria@real.local".to_string(),
                password: "SenhaAtual123!".to_string(),
                role_id: role.id,
            },
        )
        .await
        .unwrap();

    // 2. Maria loga
    let session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "maria@real.local".to_string(),
                password: "SenhaAtual123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    app_state.set_session(Some(session));
    assert!(app_state.require_session().await.is_ok());

    // 3. Proprietário redefine a senha da usuária
    app_state
        .services
        .reset_user_password(
            &owner_session,
            &user.id,
            &ResetPasswordInput {
                new_password: "NovaSenhaSegura456!".to_string(),
            },
        )
        .await
        .unwrap();

    // 4. Próxima chamada de require_session falha e encerra a sessão
    let err = app_state.require_session().await.unwrap_err();
    assert!(
        err.contains("revogada") || err.contains("alteração"),
        "Erro deve indicar sessão revogada: {err}"
    );
    assert!(
        app_state.get_session_without_touch().is_none(),
        "Sessão deve ser descartada do AppState"
    );
}

#[tokio::test]
async fn test_appstate_deleting_user_invalidates_session() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    let role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "commercial")
        .await
        .unwrap()
        .expect("Papel commercial deve existir");

    let user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Pedro Vendas".to_string(),
                email: "pedro@real.local".to_string(),
                password: "SenhaPedro123!".to_string(),
                role_id: role.id,
            },
        )
        .await
        .unwrap();

    let session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "pedro@real.local".to_string(),
                password: "SenhaPedro123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    app_state.set_session(Some(session));
    assert!(app_state.require_session().await.is_ok());

    // 3. Usuário sofre soft_delete no banco (exclusão lógica)
    let now = chrono::Utc::now().to_rfc3339();
    app_state
        .services
        .stores
        .users
        .soft_delete(&tenant_id, &user.id, &now)
        .await
        .unwrap();

    // 4. Próxima chamada é rejeitada imediatamente
    let err = app_state.require_session().await.unwrap_err();
    assert!(
        err.contains("inativa") || err.contains("desativada") || err.contains("não encontrado"),
        "Erro deve indicar exclusão/desativação: {err}"
    );
    assert!(app_state.get_session_without_touch().is_none());
}

#[tokio::test]
async fn test_appstate_regenerating_recovery_key_invalidates_other_sessions() {
    let (app_state1, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    let role = app_state1
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");

    let _tech_user = app_state1
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Ana Técnica".to_string(),
                email: "ana@real.local".to_string(),
                password: "SenhaAnaForte123!".to_string(),
                role_id: role.id,
            },
        )
        .await
        .unwrap();

    // 1. Ana loga no Dispositivo 1 (Sessão 1)
    let session_dev1 = app_state1
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "ana@real.local".to_string(),
                password: "SenhaAnaForte123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 2. Ana loga no Dispositivo 2 (Sessão 2)
    let session_dev2 = app_state1
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "ana@real.local".to_string(),
                password: "SenhaAnaForte123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    app_state1.set_session(Some(session_dev1.clone()));

    // Simula AppState 2 (Dispositivo 2)
    let app_state2 = AppState {
        services: app_state1.services.clone(),
        default_tenant_id: tenant_id.clone(),
        config_path: app_state1.config_path.clone(),
        temp_media_dir: app_state1.temp_media_dir.clone(),
        backup_service: app_state1.backup_service.clone(),
        db_pool: app_state1.db_pool.clone(),
        app_version: app_state1.app_version.clone(),
        config: Mutex::new(AppConfig::default()),
        session: Mutex::new(Some(session_dev2.clone())),
    };

    assert!(app_state1.require_session().await.is_ok());
    assert!(app_state2.require_session().await.is_ok());

    // 3. No Dispositivo 1, Ana regenera sua chave de recuperação
    let regen_res = app_state1
        .services
        .regenerate_recovery_key(&session_dev1, "SenhaAnaForte123!", &LoginPolicy::default())
        .await
        .unwrap();

    assert!(!regen_res.new_recovery_key.is_empty());

    // O AppState sincroniza a sessão atual para que ela não seja derrubada pela própria operação
    app_state1.sync_current_session_epoch().await.unwrap();

    // 4. A sessão ATUAL (Dispositivo 1) CONTINUA VÁLIDA
    assert!(
        app_state1.require_session().await.is_ok(),
        "Sessão atual no Dispositivo 1 DEVE continuar válida após regenerar a chave"
    );

    // 5. O Dispositivo 2 (que possui auth_epoch antigo) tenta executar um comando protegido
    let dev2_result = app_state2.require_session().await;
    assert!(
        dev2_result.is_err(),
        "Dispositivo 2 DEVE ter sua sessão invalidada após regeneração de chave"
    );
    let dev2_err = dev2_result.unwrap_err();
    assert!(
        dev2_err.contains("revogada"),
        "Erro deve indicar sessão revogada: {dev2_err}"
    );
    assert!(
        app_state2.get_session_without_touch().is_none(),
        "Sessão no Dispositivo 2 DEVE ser encerrada"
    );
}

#[tokio::test]
async fn test_appstate_auth_epoch_increments_only_on_specified_five_security_events() {
    use eventrent_core::UpdateUserInput;

    let (app_state, _guard, tenant_id, owner_session, db_path) = setup_real_app_state().await;

    let role1 = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");
    let role2 = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "commercial")
        .await
        .unwrap()
        .expect("Papel commercial deve existir");

    let user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Lucas Teste".to_string(),
                email: "lucas@real.local".to_string(),
                password: "SenhaBase123!".to_string(),
                role_id: role1.id,
            },
        )
        .await
        .unwrap();

    // Helper para ler auth_epoch atual no SQLite
    let get_current_epoch = || {
        let db_path = db_path.clone();
        let tenant_id = tenant_id.clone();
        let user_id = user.id.clone();
        async move {
            let pool = eventrent_store_sqlite::init_db(&db_path).await.unwrap();
            let epoch: i64 = eventrent_store_sqlite::sqlx::query_scalar(
                "SELECT auth_epoch FROM app_user WHERE tenant_id = ? AND id = ?",
            )
            .bind(&tenant_id)
            .bind(&user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            epoch
        }
    };

    assert_eq!(
        get_current_epoch().await,
        0,
        "auth_epoch inicial deve ser 0"
    );

    // Operações não-críticas NÃO devem incrementar auth_epoch:
    // A) Login repetido
    let session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "lucas@real.local".to_string(),
                password: "SenhaBase123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();
    assert_eq!(get_current_epoch().await, 0, "Login não altera auth_epoch");

    // B) Polling e touch
    app_state.set_session(Some(session.clone()));
    let _ = app_state.get_session_without_touch();
    let _ = app_state.require_session().await.unwrap();
    assert_eq!(
        get_current_epoch().await,
        0,
        "Polling/touch não altera auth_epoch"
    );

    // C) Evento de Segurança 1: Mudar perfil do usuário (UpdateUserInput com novo role_id)
    app_state
        .services
        .update_user(
            &owner_session,
            &user.id,
            &UpdateUserInput {
                name: "Lucas Silva".to_string(),
                email: "lucas@real.local".to_string(),
                role_id: role2.id,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        get_current_epoch().await,
        1,
        "auth_epoch DEVE incrementar para 1 ao mudar perfil"
    );

    // D) Evento de Segurança 2: Redefinição de senha
    app_state
        .services
        .reset_user_password(
            &owner_session,
            &user.id,
            &ResetPasswordInput {
                new_password: "NovaSenhaLucas456!".to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        get_current_epoch().await,
        2,
        "auth_epoch DEVE incrementar para 2 ao redefinir senha"
    );

    // Novo login com credencial atualizada
    let session_v2 = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "lucas@real.local".to_string(),
                password: "NovaSenhaLucas456!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // E) Evento de Segurança 3: Regenerar chave de recuperação
    app_state
        .services
        .regenerate_recovery_key(&session_v2, "NovaSenhaLucas456!", &LoginPolicy::default())
        .await
        .unwrap();
    assert_eq!(
        get_current_epoch().await,
        3,
        "auth_epoch DEVE incrementar para 3 ao regenerar chave de recuperação"
    );

    // F) Evento de Segurança 4: Desativação do usuário
    app_state
        .services
        .set_user_active(&owner_session, &user.id, false)
        .await
        .unwrap();
    assert_eq!(
        get_current_epoch().await,
        4,
        "auth_epoch DEVE incrementar para 4 ao desativar usuário"
    );

    // G) Evento de Segurança 5: Exclusão lógica (soft delete)
    let now = chrono::Utc::now().to_rfc3339();
    app_state
        .services
        .stores
        .users
        .soft_delete(&tenant_id, &user.id, &now)
        .await
        .unwrap();
    assert_eq!(
        get_current_epoch().await,
        5,
        "auth_epoch DEVE incrementar para 5 ao excluir usuário"
    );
}

#[tokio::test]
async fn test_backup_commands_rbac_technician_and_commercial_forbidden_and_owner_allowed() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Cria usuário Técnico
    let tech_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");

    let _tech_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Técnico Silva".to_string(),
                email: "tecnico@real.local".to_string(),
                password: "SenhaTech123!".to_string(),
                role_id: tech_role.id,
            },
        )
        .await
        .unwrap();

    let tech_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "tecnico@real.local".to_string(),
                password: "SenhaTech123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 2. Cria usuário Comercial
    let comm_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "commercial")
        .await
        .unwrap()
        .expect("Papel commercial deve existir");

    let _comm_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Comercial Santos".to_string(),
                email: "comercial@real.local".to_string(),
                password: "SenhaComm123!".to_string(),
                role_id: comm_role.id,
            },
        )
        .await
        .unwrap();

    let comm_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "comercial@real.local".to_string(),
                password: "SenhaComm123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 3. Testa os 8 comandos com a sessão do Técnico -> DEVE retornar Forbidden em todos
    // 1) get_backup_status
    let res = app_state.services.get_backup_status(&tech_session).await;
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "get_backup_status deve ser proibido para técnico"
    );

    // 2) set_backup_settings
    let res = app_state
        .services
        .set_backup_settings(&tech_session, &eventrent_core::BackupSettings::default())
        .await;
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "set_backup_settings deve ser proibido para técnico"
    );

    // 3) run_backup_now (autorização no core)
    let res = app_state.services.authorize_backup_operation(&tech_session);
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "run_backup_now deve ser proibido para técnico"
    );

    // 4) list_backups (autorização no core)
    let res = app_state.services.authorize_backup_operation(&tech_session);
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "list_backups deve ser proibido para técnico"
    );

    // 5) verify_backup (autorização no core)
    let res = app_state.services.authorize_backup_operation(&tech_session);
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "verify_backup deve ser proibido para técnico"
    );

    // 6) schedule_restore (autorização no core)
    let res = app_state.services.authorize_backup_operation(&tech_session);
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "schedule_restore deve ser proibido para técnico"
    );
    let res_restore = app_state
        .services
        .authorize_restore_operation(&tech_session, "SenhaQualquer", &LoginPolicy::default())
        .await;
    assert!(
        matches!(res_restore, Err(CoreError::Forbidden(_))),
        "authorize_restore_operation deve ser proibido para técnico"
    );

    // 7) choose_backup_folder (autorização no core)
    let res = app_state.services.authorize_backup_operation(&tech_session);
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "choose_backup_folder deve ser proibido para técnico"
    );

    // 8) choose_backup_file (autorização no core)
    let res = app_state.services.authorize_backup_operation(&tech_session);
    assert!(
        matches!(res, Err(CoreError::Forbidden(_))),
        "choose_backup_file deve ser proibido para técnico"
    );

    // 4. Testa os 8 comandos com a sessão do Comercial -> DEVE retornar Forbidden em todos
    assert!(
        matches!(
            app_state.services.get_backup_status(&comm_session).await,
            Err(CoreError::Forbidden(_))
        ),
        "get_backup_status deve ser proibido para comercial"
    );
    assert!(
        matches!(
            app_state
                .services
                .set_backup_settings(&comm_session, &eventrent_core::BackupSettings::default())
                .await,
            Err(CoreError::Forbidden(_))
        ),
        "set_backup_settings deve ser proibido para comercial"
    );
    assert!(
        matches!(
            app_state.services.authorize_backup_operation(&comm_session),
            Err(CoreError::Forbidden(_))
        ),
        "authorize_backup_operation deve ser proibido para comercial"
    );

    let res_comm_restore = app_state
        .services
        .authorize_restore_operation(&comm_session, "SenhaQualquer", &LoginPolicy::default())
        .await;
    assert!(
        matches!(res_comm_restore, Err(CoreError::Forbidden(_))),
        "authorize_restore_operation deve ser proibido para comercial"
    );

    // 5. Testa com o Proprietário -> DEVE ter permissão
    assert!(
        app_state
            .services
            .get_backup_status(&owner_session)
            .await
            .is_ok(),
        "Proprietário deve poder consultar backup status"
    );
    assert!(
        app_state
            .services
            .authorize_backup_operation(&owner_session)
            .is_ok(),
        "Proprietário deve ter autorização para operações de backup"
    );
    let owner_wrong_pw = app_state
        .services
        .authorize_restore_operation(
            &owner_session,
            "SenhaIncorreta#999",
            &LoginPolicy::default(),
        )
        .await;
    assert!(
        matches!(owner_wrong_pw, Err(CoreError::InvalidCredentials)),
        "schedule_restore com senha incorreta deve retornar InvalidCredentials"
    );
    let owner_right_pw = app_state
        .services
        .authorize_restore_operation(
            &owner_session,
            "SenhaForteOwner123!",
            &LoginPolicy::default(),
        )
        .await;
    assert!(
        owner_right_pw.is_ok(),
        "schedule_restore com senha correta do proprietário deve ser autorizado com sucesso"
    );
}

#[tokio::test]
async fn test_inventory_permissions_enforced_at_core_level_and_financial_masking() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Cria usuário Técnico
    let tech_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");

    let _tech_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Técnico Silva".to_string(),
                email: "tecnico_inv@real.local".to_string(),
                password: "SenhaTech123!".to_string(),
                role_id: tech_role.id,
            },
        )
        .await
        .unwrap();

    let tech_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "tecnico_inv@real.local".to_string(),
                password: "SenhaTech123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 2. Cria usuário Comercial
    let comm_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "commercial")
        .await
        .unwrap()
        .expect("Papel commercial deve existir");

    let _comm_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Comercial Santos".to_string(),
                email: "comercial_inv@real.local".to_string(),
                password: "SenhaComm123!".to_string(),
                role_id: comm_role.id,
            },
        )
        .await
        .unwrap();

    let comm_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "comercial_inv@real.local".to_string(),
                password: "SenhaComm123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 2.1 Cria usuário Estoque (warehouse)
    let wh_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "warehouse")
        .await
        .unwrap()
        .expect("Papel warehouse deve existir");

    let _wh_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Estoquista Oliveira".to_string(),
                email: "estoque_inv@real.local".to_string(),
                password: "SenhaEstoque123!".to_string(),
                role_id: wh_role.id,
            },
        )
        .await
        .unwrap();

    let wh_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "estoque_inv@real.local".to_string(),
                password: "SenhaEstoque123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 2.2 Cria usuário Financeiro (finance)
    let fin_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "finance")
        .await
        .unwrap()
        .expect("Papel finance deve existir");

    let _fin_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Financeiro Costa".to_string(),
                email: "financeiro_inv@real.local".to_string(),
                password: "SenhaFinanceiro123!".to_string(),
                role_id: fin_role.id,
            },
        )
        .await
        .unwrap();

    let fin_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "financeiro_inv@real.local".to_string(),
                password: "SenhaFinanceiro123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 3. Validação R1: Leitura permitida para Comercial e Técnico
    let comm_warehouses = app_state
        .services
        .list_warehouses(&comm_session, false)
        .await;
    assert!(
        comm_warehouses.is_ok(),
        "Comercial com inventory:read deve poder listar depósitos"
    );

    let tech_warehouses = app_state
        .services
        .list_warehouses(&tech_session, false)
        .await;
    assert!(
        tech_warehouses.is_ok(),
        "Técnico com inventory:read deve poder listar depósitos"
    );

    // 3.1 Mutações PROIBIDAS (Forbidden) para Comercial e Técnico (sem inventory:manage)
    let create_wh_input = eventrent_core::domain::inventory::CreateWarehouseInput {
        name: "Depósito Proibido".to_string(),
        code: "PROIB-01".to_string(),
        description: None,
        address_line1: None,
        address_line2: None,
        city: None,
        state: None,
        postal_code: None,
        is_default: None,
    };

    assert!(
        matches!(
            app_state
                .services
                .create_warehouse(&comm_session, &create_wh_input)
                .await,
            Err(CoreError::Forbidden(_))
        ),
        "Comercial não deve poder criar depósitos"
    );

    assert!(
        matches!(
            app_state
                .services
                .create_warehouse(&tech_session, &create_wh_input)
                .await,
            Err(CoreError::Forbidden(_))
        ),
        "Técnico não deve poder criar depósitos (requer inventory:manage)"
    );

    // 4. Estoque cria depósito com sucesso (possui inventory:manage)
    let wh_created = app_state
        .services
        .create_warehouse(
            &wh_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Galpão Operacional".to_string(),
                code: "GALP-OPER".to_string(),
                description: Some("Criado pelo estoquista".to_string()),
                address_line1: None,
                address_line2: None,
                city: Some("São Paulo".to_string()),
                state: Some("SP".to_string()),
                postal_code: None,
                is_default: Some(false),
            },
        )
        .await
        .expect("Estoque com inventory:manage deve conseguir criar depósito");

    // 5. Cadastro de modelo com valores financeiros (Proprietário)
    let category = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::CreateCategoryInput {
                parent_id: None,
                name: "Áudio".to_string(),
                description: None,
                sort_order: 1,
                active: true,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .expect("Proprietário deve conseguir cadastrar categoria");

    let cat_input = eventrent_core::CreateEquipmentModelInput {
        category_id: category.id,
        brand_id: None,
        name: "Microfone Shure SM58".to_string(),
        model_code: None,
        sku: None,
        ean: None,
        ncm: None,
        description: None,
        control_mode: eventrent_core::ControlMode::Serialized,
        weight_kg: None,
        length_cm: None,
        width_cm: None,
        height_cm: None,
        power_watts: None,
        voltage: None,
        amperage: None,
        requires_case: false,
        units_per_case: None,
        daily_rate_cents: Some(5000),
        replacement_value_cents: Some(120000),
        cost_price_cents: Some(85000),
        active: true,
        attribute_values: vec![],
        label_code: None,
        label_pattern: None,
    };

    let model = app_state
        .services
        .create_equipment_model(&owner_session, &cat_input)
        .await
        .expect("Proprietário deve conseguir cadastrar modelo");

    // 6. Teste R1: Técnico tenta criar unidade física -> Forbidden!
    let unit_create_input = eventrent_core::domain::inventory::CreateEquipmentUnitInput {
        equipment_model_id: model.model.id.clone(),
        warehouse_id: Some(wh_created.id.clone()),
        serial_number: Some("SHURE-SN-999".to_string()),
        physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
        notes: Some("Unidade nova na caixa".to_string()),
        acquisition_date: None,
        warranty_expires_at: None,
        acquisition_cost_cents: Some(85000),
        supplier_id: None,
        invoice_number: Some("NF-9999".to_string()),
        origin: None,
        return_by: None,
        usage_hours: None,
        location_note: None,
        batch_id: None,
        container_id: None,
    };

    assert!(
        matches!(
            app_state
                .services
                .create_equipment_unit(&tech_session, &unit_create_input)
                .await,
            Err(CoreError::Forbidden(_))
        ),
        "Técnico deve receber Forbidden ao tentar criar unidade física"
    );

    // 7. Estoque cria unidade física com sucesso
    // (Nota: Estoque sem finance:manage não pode definir acquisition_cost_cents)
    let unit_create_wh = eventrent_core::domain::inventory::CreateEquipmentUnitInput {
        acquisition_cost_cents: None,
        invoice_number: None,
        ..unit_create_input.clone()
    };
    let unit = app_state
        .services
        .create_equipment_unit(&wh_session, &unit_create_wh)
        .await
        .expect("Estoquista deve conseguir tombar unidade física");

    assert_eq!(unit.patrimony_tag, "EQ000001");

    // 8. Técnico tenta mutações na unidade criada -> Forbidden em todas!
    let update_inp = eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
        expected_updated_at: unit.updated_at.clone(),
        warehouse_id: None,
        serial_number: Some("SHURE-SN-EDIT".to_string()),
        status: Some(eventrent_core::domain::inventory::UnitStatus::Maintenance),
        physical_condition: None,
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
        active: None,
        status_change_reason: Some("Manutenção preventiva".to_string()),
        container_id: None,
    };
    assert!(
        matches!(
            app_state
                .services
                .update_equipment_unit(&tech_session, &unit.id, &update_inp)
                .await,
            Err(CoreError::Forbidden(_))
        ),
        "Técnico deve receber Forbidden em update_equipment_unit"
    );

    let decommission_inp = eventrent_core::domain::inventory::DecommissionEquipmentUnitInput {
        expected_updated_at: unit.updated_at.clone(),
        reason: "Baixa não autorizada".to_string(),
    };
    assert!(
        matches!(
            app_state
                .services
                .decommission_equipment_unit(&tech_session, &unit.id, &decommission_inp)
                .await,
            Err(CoreError::Forbidden(_))
        ),
        "Técnico deve receber Forbidden em decommission_equipment_unit"
    );

    let mov_inp = eventrent_core::domain::inventory::RecordStockMovementInput {
        equipment_model_id: model.model.id.clone(),
        from_warehouse_id: Some(wh_created.id.clone()),
        to_warehouse_id: None,
        movement_type: eventrent_core::domain::inventory::StockMovementType::LossOut,
        quantity: 1,
        reason: "Perda declarada por técnico".to_string(),
        reference_id: None,
    };
    assert!(
        matches!(
            app_state
                .services
                .record_stock_movement(&tech_session, &mov_inp)
                .await,
            Err(CoreError::Forbidden(_))
        ),
        "Técnico deve receber Forbidden em record_stock_movement"
    );

    // 9. Técnico e Estoque conseguem LER unidades físicas
    let units_tech = app_state
        .services
        .list_equipment_units(&tech_session, &Default::default())
        .await;
    assert!(
        units_tech.is_ok(),
        "Técnico deve conseguir ler list_equipment_units"
    );
    let units_tech = units_tech.unwrap();
    assert_eq!(units_tech.items.len(), 1);

    // 10. Teste R5 de Redação Financeira em todas as saídas
    // Proprietário -> dados financeiros presentes no modelo
    let owner_m = app_state
        .services
        .get_equipment_model(&owner_session, &model.model.id)
        .await
        .unwrap();
    assert_eq!(owner_m.model.cost_price_cents, Some(85000));
    assert_eq!(owner_m.model.replacement_value_cents, Some(120000));

    // Financeiro -> dados financeiros presentes no modelo
    let fin_m = app_state
        .services
        .get_equipment_model(&fin_session, &model.model.id)
        .await
        .unwrap();
    assert_eq!(fin_m.model.cost_price_cents, Some(85000));
    assert_eq!(fin_m.model.replacement_value_cents, Some(120000));

    // Técnico -> dados financeiros mascarados (None)
    let tech_m = app_state
        .services
        .get_equipment_model(&tech_session, &model.model.id)
        .await
        .unwrap();
    assert_eq!(tech_m.model.cost_price_cents, None);
    assert_eq!(tech_m.model.replacement_value_cents, None);

    // Estoquista -> dados financeiros mascarados (None)
    let wh_m = app_state
        .services
        .get_equipment_model(&wh_session, &model.model.id)
        .await
        .unwrap();
    assert_eq!(wh_m.model.cost_price_cents, None);
    assert_eq!(wh_m.model.replacement_value_cents, None);

    // R5: Varredura de serialização JSON para Técnico e Estoquista (não pode conter os números)
    let tech_m_json = serde_json::to_string(&tech_m).unwrap();
    assert!(
        !tech_m_json.contains("85000") && !tech_m_json.contains("120000"),
        "JSON serializado para técnico não pode expor valores financeiros"
    );

    let wh_m_json = serde_json::to_string(&wh_m).unwrap();
    assert!(
        !wh_m_json.contains("85000") && !wh_m_json.contains("120000"),
        "JSON serializado para estoquista não pode expor valores financeiros"
    );

    let tech_u_json = serde_json::to_string(&units_tech).unwrap();
    assert!(
        !tech_u_json.contains("85000"),
        "JSON serializado de unidades para técnico não pode expor custo de aquisição"
    );
}

#[tokio::test]
async fn test_inventory_audit_log_transactional_and_financial_free() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Cria marca, categoria e modelo serializado
    let brand = app_state
        .services
        .create_brand(
            &owner_session,
            &eventrent_core::domain::catalog::CreateBrandInput {
                name: "Audit Brand".to_string(),
                active: true,
            },
        )
        .await
        .unwrap();

    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Audit Category".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 0,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: Some(brand.id.clone()),
                name: "Audit Model".to_string(),
                model_code: Some("AUD-01".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(10000),
                replacement_value_cents: Some(80000),
                cost_price_cents: Some(50000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // 2. Criação de depósito
    let wh_a = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Audit A".to_string(),
                code: "WHA-AUD".to_string(),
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

    // 3. Atualização de depósito
    let wh_a_updated = app_state
        .services
        .update_warehouse(
            &owner_session,
            &wh_a.id,
            &eventrent_core::domain::inventory::UpdateWarehouseInput {
                expected_updated_at: wh_a.updated_at.clone(),
                name: "Depósito Audit A Renomeado".to_string(),
                code: "WHA-AUD".to_string(),
                description: None,
                address_line1: None,
                address_line2: None,
                city: None,
                state: None,
                postal_code: None,
                active: None,
            },
        )
        .await
        .unwrap();

    // 4. Desativação de depósito
    let wh_a_deactivated = app_state
        .services
        .update_warehouse(
            &owner_session,
            &wh_a.id,
            &eventrent_core::domain::inventory::UpdateWarehouseInput {
                expected_updated_at: wh_a_updated.updated_at.clone(),
                name: wh_a_updated.name.clone(),
                code: "WHA-AUD".to_string(),
                description: None,
                address_line1: None,
                address_line2: None,
                city: None,
                state: None,
                postal_code: None,
                active: Some(false),
            },
        )
        .await
        .unwrap();

    // 5. Reativação de depósito
    let wh_a_reactivated = app_state
        .services
        .update_warehouse(
            &owner_session,
            &wh_a.id,
            &eventrent_core::domain::inventory::UpdateWarehouseInput {
                expected_updated_at: wh_a_deactivated.updated_at.clone(),
                name: wh_a_deactivated.name.clone(),
                code: "WHA-AUD".to_string(),
                description: None,
                address_line1: None,
                address_line2: None,
                city: None,
                state: None,
                postal_code: None,
                active: Some(true),
            },
        )
        .await
        .unwrap();

    // 6. Criação de depósito B e definição de padrão
    let wh_b = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Audit B".to_string(),
                code: "WHB-AUD".to_string(),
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

    app_state
        .services
        .set_default_warehouse(&owner_session, &wh_b.id)
        .await
        .unwrap();

    // 7. Exclusão de depósito A (não padrão e sem unidades)
    app_state
        .services
        .delete_warehouse(&owner_session, &wh_a_reactivated.id)
        .await
        .unwrap();

    // 8. Criação de unidade física com valores financeiros (custo e nota)
    let unit_1 = app_state
        .services
        .create_equipment_unit(
            &owner_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model.model.id.clone(),
                warehouse_id: Some(wh_b.id.clone()),
                serial_number: Some("AUD-SN-001".to_string()),
                physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
                notes: Some("Unidade para auditoria".to_string()),
                acquisition_date: Some("2026-11-28".to_string()),
                warranty_expires_at: None,
                acquisition_cost_cents: Some(199900),
                supplier_id: None,
                invoice_number: Some("NF-AUD-SECRET-888".to_string()),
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

    // 9. Atualização de unidade física (mudança de status e campos financeiros)
    let unit_1_updated = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &unit_1.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: unit_1.updated_at.clone(),
                warehouse_id: None,
                serial_number: Some("AUD-SN-001-MOD".to_string()),
                status: Some(eventrent_core::domain::inventory::UnitStatus::Maintenance),
                physical_condition: Some(
                    eventrent_core::domain::inventory::PhysicalCondition::Good,
                ),
                notes: Some("Enviado para manutenção preventiva".to_string()),
                acquisition_date: None,
                warranty_expires_at: None,
                acquisition_cost_cents: Some(188800),
                supplier_id: None,
                invoice_number: Some("NF-AUD-SECRET-999".to_string()),
                origin: None,
                return_by: None,
                usage_hours: None,
                location_note: None,
                active: None,
                status_change_reason: Some("Manutenção preventiva regular".to_string()),
                container_id: None,
            },
        )
        .await
        .unwrap();

    // 10. Baixa patrimonial (decommission)
    let unit_1_decommissioned = app_state
        .services
        .decommission_equipment_unit(
            &owner_session,
            &unit_1.id,
            &eventrent_core::domain::inventory::DecommissionEquipmentUnitInput {
                expected_updated_at: unit_1_updated.updated_at.clone(),
                reason: "Equipamento danificado irreparavelmente no transporte".to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        unit_1_decommissioned.status,
        eventrent_core::domain::inventory::UnitStatus::Decommissioned
    );

    // 11. Criação e exclusão (<24h) de unidade física por engano
    let unit_2 = app_state
        .services
        .create_equipment_unit(
            &owner_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model.model.id.clone(),
                warehouse_id: Some(wh_b.id.clone()),
                serial_number: Some("AUD-SN-MISTAKE".to_string()),
                physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
                notes: Some("Cadastrada por engano".to_string()),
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

    app_state
        .services
        .delete_equipment_unit(&owner_session, &unit_2.id)
        .await
        .unwrap();

    // 12. Movimento avulso de quantidade em modelo a granel (quantity)
    let bulk_model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: Some(brand.id.clone()),
                name: "Audit Bulk Model (Cabos)".to_string(),
                model_code: Some("CAB-01".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Quantity,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(1000),
                replacement_value_cents: Some(5000),
                cost_price_cents: Some(2500),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let mov_input = eventrent_core::domain::inventory::RecordStockMovementInput {
        equipment_model_id: bulk_model.model.id.clone(),
        from_warehouse_id: None,
        to_warehouse_id: Some(wh_b.id.clone()),
        movement_type: eventrent_core::domain::inventory::StockMovementType::PurchaseIn,
        quantity: 5,
        reason: "Entrada avulsa para auditoria".to_string(),
        reference_id: None,
    };
    app_state
        .services
        .record_stock_movement(&owner_session, &mov_input)
        .await
        .unwrap();

    // 13. Verificação do AuditLog: todos os registros existem
    let logs = app_state
        .services
        .stores
        .audit
        .list_by_tenant(&tenant_id, 200)
        .await
        .unwrap();

    let has_action = |act: &str| logs.iter().any(|l| l.action == act);
    assert!(
        has_action("inventory.warehouse.created"),
        "Deve conter audit de warehouse.created"
    );
    assert!(
        has_action("inventory.warehouse.updated"),
        "Deve conter audit de warehouse.updated"
    );
    assert!(
        has_action("inventory.warehouse.deactivated"),
        "Deve conter audit de warehouse.deactivated"
    );
    assert!(
        has_action("inventory.warehouse.activated"),
        "Deve conter audit de warehouse.activated"
    );
    assert!(
        has_action("inventory.warehouse.default_set"),
        "Deve conter audit de warehouse.default_set"
    );
    assert!(
        has_action("inventory.warehouse.deleted"),
        "Deve conter audit de warehouse.deleted"
    );
    assert!(
        has_action("inventory.equipment_unit.created"),
        "Deve conter audit de unit.created"
    );
    assert!(
        has_action("inventory.equipment_unit.updated"),
        "Deve conter audit de unit.updated"
    );
    assert!(
        has_action("inventory.equipment_unit.decommissioned"),
        "Deve conter audit de unit.decommissioned"
    );
    assert!(
        has_action("inventory.equipment_unit.deleted"),
        "Deve conter audit de unit.deleted"
    );
    assert!(
        has_action("inventory.stock_movement.recorded"),
        "Deve conter audit de stock_movement.recorded"
    );

    // 14. Verificação R1 rigorosa: ausência absoluta de valores financeiros em TODOS os audit logs
    for log in &logs {
        assert!(
            !log.summary.contains("199900") && !log.summary.contains("188800"),
            "AuditLog summary não pode conter valores de custo numéricos: {}",
            log.summary
        );
        assert!(
            !log.summary.contains("NF-AUD-SECRET"),
            "AuditLog summary não pode conter número de nota fiscal: {}",
            log.summary
        );
        assert!(
            !log.summary.contains("R$") && !log.summary.contains('$'),
            "AuditLog summary não pode conter cifras monetárias: {}",
            log.summary
        );
    }
}

#[tokio::test]
async fn test_inventory_balance_ledger_unit_count_reconciliation_and_all_state_pairs() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Criação dos depósitos de teste
    let wh_matriz = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Matriz".to_string(),
                code: "MTZ".to_string(),
                description: None,
                address_line1: None,
                address_line2: None,
                city: None,
                state: None,
                postal_code: None,
                is_default: Some(true),
            },
        )
        .await
        .unwrap();

    let wh_filial = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Filial".to_string(),
                code: "FIL".to_string(),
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

    // 2. Modelo serializado
    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Iluminação Profissional".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let serial_model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Moving Head Spot 350W".to_string(),
                model_code: Some("MHS-350".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(12000),
                cost_price_cents: Some(400000),
                replacement_value_cents: Some(550000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // =========================================================================
    // PARTE A: Operações de Unidades Serializadas e Ciclo Completo de Estados
    // =========================================================================
    // Criação de 10 unidades físicas na Matriz
    let mut units = Vec::new();
    for i in 1..=10 {
        let u = app_state
            .services
            .create_equipment_unit(
                &owner_session,
                &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                    equipment_model_id: serial_model.model.id.clone(),
                    warehouse_id: Some(wh_matriz.id.clone()),
                    serial_number: Some(format!("SN-MHS-{i:03}")),
                    physical_condition: Some(
                        eventrent_core::domain::inventory::PhysicalCondition::New,
                    ),
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    acquisition_cost_cents: Some(400000),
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
        units.push(u);
    }

    // Transferência física de 4 unidades (índices 6..10) para a Filial
    for u in &mut units[6..10] {
        let updated = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: Some(wh_filial.id.clone()),
                    serial_number: None,
                    status: None,
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: None,
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = updated;
    }

    // Matriz agora tem 6 unidades (0..6). Vamos exercitar todos os pares da máquina de estados:
    // Unidade 0: Available -> Maintenance -> Available
    {
        let u = &mut units[0];
        let upd1 = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Maintenance),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Manutenção preventiva".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd1;

        let bal = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(bal.quantity_on_hand, 6);
        assert_eq!(bal.quantity_maintenance, 1);

        let upd2 = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Available),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Retorno de manutenção".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd2;

        let bal = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(bal.quantity_on_hand, 6);
        assert_eq!(bal.quantity_maintenance, 0);
    }

    // Unidade 1: Available -> Damaged -> Maintenance
    {
        let u = &mut units[1];
        let upd1 = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Damaged),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Avaria constatada".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd1;

        let bal = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(bal.quantity_on_hand, 6);
        assert_eq!(bal.quantity_maintenance, 0);

        let upd2 = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Maintenance),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Envio de avariado para conserto".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd2;

        let bal = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(bal.quantity_on_hand, 6);
        assert_eq!(bal.quantity_maintenance, 1);
    }

    // Unidade 2: Available -> Lost -> Available (Recuperação de unidade perdida via RecoveryIn)
    {
        let u = &mut units[2];
        let upd_lost = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Lost),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Extravio declarado".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd_lost;

        // Saldo on_hand cai de 6 para 5
        let bal_lost = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(bal_lost.quantity_on_hand, 5);

        // Recuperar a unidade (Lost -> Available): deve emitir RecoveryIn e reincorporar +1 ao saldo
        let upd_recov = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Available),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Unidade localizada e recuperada".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd_recov;

        let bal_recovered = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(
            bal_recovered.quantity_on_hand, 6,
            "Recuperação de unidade perdida deve somar +1 de volta ao quantity_on_hand"
        );
    }

    // Unidade 3: Baixa definitiva (Decommissioned)
    {
        let u = &mut units[3];
        app_state
            .services
            .decommission_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::DecommissionEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    reason: "Equipamento obsoleto e irrecuperável".to_string(),
                },
            )
            .await
            .unwrap();

        let bal_decom = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(
            bal_decom.quantity_on_hand, 5,
            "Baixa de unidade deve diminuir saldo para 5"
        );
    }

    // Unidade 4: Available -> Damaged -> Lost (Par damaged -> lost)
    {
        let u = &mut units[4];
        let upd_dmg = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Damaged),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Dano durante evento".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd_dmg;

        let bal_dmg = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(bal_dmg.quantity_on_hand, 5);
        assert_eq!(bal_dmg.quantity_maintenance, 1);

        let upd_lost = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Lost),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Item avariado foi perdido em trânsito".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd_lost;

        let bal_lost = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(
            bal_lost.quantity_on_hand, 4,
            "damaged -> lost deve subtrair 1 de on_hand"
        );
        assert_eq!(
            bal_lost.quantity_maintenance, 1,
            "damaged -> lost não deve alterar maintenance"
        );
    }

    // Unidade 5: Available -> Damaged -> Decommissioned (Par damaged -> decommissioned)
    {
        let u = &mut units[5];
        let upd_dmg = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Damaged),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Dano estrutural grave".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd_dmg;

        let decom = app_state
            .services
            .decommission_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::DecommissionEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    reason: "Equipamento avariado sem possibilidade de conserto".to_string(),
                },
            )
            .await
            .unwrap();
        *u = decom;

        let bal_decom = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(
            bal_decom.quantity_on_hand, 3,
            "damaged -> decommissioned deve subtrair 1 de on_hand"
        );
        assert_eq!(
            bal_decom.quantity_maintenance, 1,
            "damaged -> decommissioned não altera maintenance"
        );
    }

    // Unidade 1: Atualmente em Maintenance -> Lost (Par maintenance -> lost)
    {
        let u = &mut units[1];
        let upd_lost = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Lost),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some(
                        "Extraviado durante envio para assistência técnica".to_string(),
                    ),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd_lost;

        let bal_maint_lost = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(
            bal_maint_lost.quantity_on_hand, 2,
            "maintenance -> lost deve decrementar quantity_on_hand"
        );
        assert_eq!(
            bal_maint_lost.quantity_maintenance, 0,
            "maintenance -> lost deve decrementar quantity_maintenance"
        );
    }

    // Unidade 0: Atualmente em Available -> Maintenance -> Decommissioned (Par maintenance -> decommissioned)
    {
        let u = &mut units[0];
        let upd_maint = app_state
            .services
            .update_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    warehouse_id: None,
                    serial_number: None,
                    status: Some(eventrent_core::domain::inventory::UnitStatus::Maintenance),
                    physical_condition: None,
                    notes: None,
                    acquisition_date: None,
                    warranty_expires_at: None,
                    origin: None,
                    return_by: None,
                    usage_hours: None,
                    location_note: None,
                    acquisition_cost_cents: None,
                    supplier_id: None,
                    invoice_number: None,
                    active: None,
                    status_change_reason: Some("Envio para laudo técnico de descarte".to_string()),
                    container_id: None,
                },
            )
            .await
            .unwrap();
        *u = upd_maint;

        let bal_maint = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(bal_maint.quantity_on_hand, 2);
        assert_eq!(bal_maint.quantity_maintenance, 1);

        let decom = app_state
            .services
            .decommission_equipment_unit(
                &owner_session,
                &u.id,
                &eventrent_core::domain::inventory::DecommissionEquipmentUnitInput {
                    expected_updated_at: u.updated_at.clone(),
                    reason: "Laudo técnico constatou perda total por obsolescência irreversível"
                        .to_string(),
                },
            )
            .await
            .unwrap();
        *u = decom;

        let bal_maint_decom = app_state
            .services
            .get_stock_balance(&owner_session, &wh_matriz.id, &serial_model.model.id)
            .await
            .unwrap();
        assert_eq!(
            bal_maint_decom.quantity_on_hand, 1,
            "maintenance -> decommissioned deve decrementar on_hand"
        );
        assert_eq!(
            bal_maint_decom.quantity_maintenance, 0,
            "maintenance -> decommissioned deve decrementar quantity_maintenance"
        );
    }

    // =========================================================================
    // Conciliação Matemática em Ambos os Depósitos (Matriz e Filial)
    // =========================================================================
    for wh in [&wh_matriz, &wh_filial] {
        let bal = app_state
            .services
            .get_stock_balance(&owner_session, &wh.id, &serial_model.model.id)
            .await
            .unwrap();

        // 1. Livro-Razão: busca todos os movimentos e calcula o saldo líquido
        let movs = app_state
            .services
            .list_stock_movements(
                &owner_session,
                &eventrent_core::domain::inventory::StockMovementFilter {
                    equipment_model_id: Some(serial_model.model.id.clone()),
                    equipment_unit_id: None,
                    warehouse_id: Some(wh.id.clone()),
                    movement_type: None,
                    limit: Some(500),
                },
            )
            .await
            .unwrap();

        let mut ledger_on_hand = 0i64;
        let mut ledger_maintenance = 0i64;
        for m in &movs {
            let eff = eventrent_core::domain::inventory::calculate_stock_balance_effect(
                m.movement_type,
                m.quantity,
                m.from_warehouse_id.as_deref() == Some(&wh.id),
                m.to_warehouse_id.as_deref() == Some(&wh.id),
                m.previous_unit_status,
                m.new_unit_status,
            );
            if m.from_warehouse_id.as_deref() == Some(&wh.id) {
                ledger_on_hand += eff.from_on_hand_delta;
                ledger_maintenance += eff.from_maintenance_delta;
            }
            if m.to_warehouse_id.as_deref() == Some(&wh.id) {
                ledger_on_hand += eff.to_on_hand_delta;
                ledger_maintenance += eff.to_maintenance_delta;
            }
        }

        assert_eq!(
            bal.quantity_on_hand, ledger_on_hand,
            "Saldo quantity_on_hand deve ser idêntico à soma algébrica do livro-razão no depósito {}",
            wh.code
        );
        assert_eq!(
            bal.quantity_maintenance, ledger_maintenance,
            "Saldo quantity_maintenance deve ser idêntico à soma algébrica do livro-razão no depósito {}",
            wh.code
        );

        // 2. Contagem Física das Unidades no Depósito
        let units_in_wh = app_state
            .services
            .list_equipment_units(
                &owner_session,
                &eventrent_core::domain::inventory::EquipmentUnitFilter {
                    equipment_model_id: Some(serial_model.model.id.clone()),
                    warehouse_id: Some(wh.id.clone()),
                    status: None,
                    search: None,
                    active_only: Some(true),
                    limit: Some(500),
                    cursor: None,
                    batch_id: None,
                    container_id: None,
                },
            )
            .await
            .unwrap();

        let physical_on_hand = units_in_wh
            .items
            .iter()
            .filter(|u| {
                matches!(
                    u.unit.status,
                    eventrent_core::domain::inventory::UnitStatus::Available
                        | eventrent_core::domain::inventory::UnitStatus::Maintenance
                        | eventrent_core::domain::inventory::UnitStatus::Damaged
                )
            })
            .count() as i64;

        let physical_maintenance = units_in_wh
            .items
            .iter()
            .filter(|u| u.unit.status == eventrent_core::domain::inventory::UnitStatus::Maintenance)
            .count() as i64;

        assert_eq!(
            bal.quantity_on_hand, physical_on_hand,
            "Saldo quantity_on_hand deve coincidir com contagem de unidades ativas físicas no depósito {}",
            wh.code
        );
        assert_eq!(
            bal.quantity_maintenance, physical_maintenance,
            "Saldo quantity_maintenance deve coincidir com contagem de unidades em manutenção no depósito {}",
            wh.code
        );
    }

    // =========================================================================
    // PARTE B: Operações Quantitativas (Bulk)
    // =========================================================================
    let bulk_model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Cabo DMX XLR 5m".to_string(),
                model_code: Some("CAB-DMX-5M".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Quantity,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(1500),
                cost_price_cents: Some(3500),
                replacement_value_cents: Some(5000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // 1. Entrada de 100 cabos na Matriz (PurchaseIn)
    app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: bulk_model.model.id.clone(),
                from_warehouse_id: None,
                to_warehouse_id: Some(wh_matriz.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::PurchaseIn,
                quantity: 100,
                reason: "Compra inicial de cabos DMX".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    // 2. Transferência de 35 cabos da Matriz para a Filial (TransferOut com from e to)
    app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: bulk_model.model.id.clone(),
                from_warehouse_id: Some(wh_matriz.id.clone()),
                to_warehouse_id: Some(wh_filial.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::TransferOut,
                quantity: 35,
                reason: "Transferência de lote para filial".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    // 3. Ajuste positivo de 10 cabos na Filial (AdjustmentIn)
    app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: bulk_model.model.id.clone(),
                from_warehouse_id: None,
                to_warehouse_id: Some(wh_filial.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::AdjustmentIn,
                quantity: 10,
                reason: "Ajuste de contagem periódica na filial".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    // 4. Perda de 5 cabos na Matriz (LossOut)
    app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: bulk_model.model.id.clone(),
                from_warehouse_id: Some(wh_matriz.id.clone()),
                to_warehouse_id: None,
                movement_type: eventrent_core::domain::inventory::StockMovementType::LossOut,
                quantity: 5,
                reason: "Cabos rompidos descartados".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    // Conciliação Quantitativa:
    // Matriz esperada: 100 - 35 - 5 = 60
    let bal_bulk_matriz = app_state
        .services
        .get_stock_balance(&owner_session, &wh_matriz.id, &bulk_model.model.id)
        .await
        .unwrap();
    assert_eq!(bal_bulk_matriz.quantity_on_hand, 60);

    // Filial esperada: 35 + 10 = 45
    let bal_bulk_filial = app_state
        .services
        .get_stock_balance(&owner_session, &wh_filial.id, &bulk_model.model.id)
        .await
        .unwrap();
    assert_eq!(bal_bulk_filial.quantity_on_hand, 45);

    // Prova matemática do razão bulk para ambos os depósitos:
    for (wh, expected_qty) in [(&wh_matriz, 60), (&wh_filial, 45)] {
        let movs = app_state
            .services
            .list_stock_movements(
                &owner_session,
                &eventrent_core::domain::inventory::StockMovementFilter {
                    equipment_model_id: Some(bulk_model.model.id.clone()),
                    equipment_unit_id: None,
                    warehouse_id: Some(wh.id.clone()),
                    movement_type: None,
                    limit: Some(500),
                },
            )
            .await
            .unwrap();

        let mut sum_bulk = 0i64;
        for m in &movs {
            let eff = eventrent_core::domain::inventory::calculate_stock_balance_effect(
                m.movement_type,
                m.quantity,
                m.from_warehouse_id.as_deref() == Some(&wh.id),
                m.to_warehouse_id.as_deref() == Some(&wh.id),
                None,
                None,
            );
            if m.from_warehouse_id.as_deref() == Some(&wh.id) {
                sum_bulk += eff.from_on_hand_delta;
            }
            if m.to_warehouse_id.as_deref() == Some(&wh.id) {
                sum_bulk += eff.to_on_hand_delta;
            }
        }
        assert_eq!(sum_bulk, expected_qty);
    }
}

#[tokio::test]
async fn test_inventory_negative_balance_prevention_zero_balance_and_excess_transfer() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    let wh = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Negativo Teste".to_string(),
                code: "WH-NEG".to_string(),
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

    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Cabos e Adaptadores".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Cabo HDMI 2.1 10m".to_string(),
                model_code: Some("CAB-HDMI-10M".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Quantity,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(2000),
                cost_price_cents: Some(5000),
                replacement_value_cents: Some(8000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // 1. Saída com saldo zero: Deve ser rejeitada na camada de serviço com CoreError::Validation
    let err_zero = app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: model.model.id.clone(),
                from_warehouse_id: Some(wh.id.clone()),
                to_warehouse_id: None,
                movement_type: eventrent_core::domain::inventory::StockMovementType::LossOut,
                quantity: 1,
                reason: "Tentativa de perda com saldo zero".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap_err();

    assert!(
        matches!(err_zero, eventrent_core::CoreError::Validation(_)),
        "Tentativa de saída com saldo zero deve retornar CoreError::Validation: {:?}",
        err_zero
    );

    // 2. Adiciona 5 unidades
    app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: model.model.id.clone(),
                from_warehouse_id: None,
                to_warehouse_id: Some(wh.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::PurchaseIn,
                quantity: 5,
                reason: "Entrada inicial de 5 cabos".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    // 3. Transferência de 10 unidades (maior que o saldo atual de 5): Deve ser rejeitada com Validation
    let wh2 = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Destino Teste".to_string(),
                code: "WH-DEST".to_string(),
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

    let err_excess = app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: model.model.id.clone(),
                from_warehouse_id: Some(wh.id.clone()),
                to_warehouse_id: Some(wh2.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::TransferOut,
                quantity: 10,
                reason: "Tentativa de transferência acima do saldo disponível".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap_err();

    assert!(
        matches!(err_excess, eventrent_core::CoreError::Validation(_)),
        "Transferência superior ao saldo disponível deve retornar CoreError::Validation: {:?}",
        err_excess
    );
}

#[tokio::test]
async fn test_inventory_negative_balance_concurrency_race_condition() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    let wh = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Race Test".to_string(),
                code: "WH-RACE".to_string(),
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

    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Áudio Concorrência".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Microfone Shure SM58".to_string(),
                model_code: Some("MIC-SM58-RACE".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Quantity,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(5000),
                cost_price_cents: Some(60000),
                replacement_value_cents: Some(80000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // Adiciona exatamente 1 microfone em estoque
    app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: model.model.id.clone(),
                from_warehouse_id: None,
                to_warehouse_id: Some(wh.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::PurchaseIn,
                quantity: 1,
                reason: "Entrada de 1 único item para teste de corrida".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    // Duas saídas concorrentes do último item via tokio::join!
    let mov1 = eventrent_core::domain::inventory::RecordStockMovementInput {
        equipment_model_id: model.model.id.clone(),
        from_warehouse_id: Some(wh.id.clone()),
        to_warehouse_id: None,
        movement_type: eventrent_core::domain::inventory::StockMovementType::LossOut,
        quantity: 1,
        reason: "Saída concorrente 1".to_string(),
        reference_id: None,
    };

    let mov2 = eventrent_core::domain::inventory::RecordStockMovementInput {
        equipment_model_id: model.model.id.clone(),
        from_warehouse_id: Some(wh.id.clone()),
        to_warehouse_id: None,
        movement_type: eventrent_core::domain::inventory::StockMovementType::LossOut,
        quantity: 1,
        reason: "Saída concorrente 2".to_string(),
        reference_id: None,
    };

    let (res1, res2) = tokio::join!(
        app_state
            .services
            .record_stock_movement(&owner_session, &mov1),
        app_state
            .services
            .record_stock_movement(&owner_session, &mov2),
    );

    let successes = [res1.is_ok(), res2.is_ok()]
        .iter()
        .filter(|&&ok| ok)
        .count();
    let failures = [res1.is_err(), res2.is_err()]
        .iter()
        .filter(|&&err| err)
        .count();

    assert_eq!(
        successes, 1,
        "Exatamente uma das saídas concorrentes deve vencer"
    );
    assert_eq!(
        failures, 1,
        "Exatamente uma das saídas concorrentes deve falhar"
    );

    // Saldo final deve ser exatamente 0, nunca negativo
    let bal = app_state
        .services
        .get_stock_balance(&owner_session, &wh.id, &model.model.id)
        .await
        .unwrap();
    assert_eq!(
        bal.quantity_on_hand, 0,
        "Saldo final deve ser exatamente 0 após a corrida"
    );
}

#[tokio::test]
async fn test_inventory_database_trigger_blocks_negative_balance_when_service_bypassed() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    let wh = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Trigger Test".to_string(),
                code: "WH-TRG".to_string(),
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

    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Estruturas e Box Truss".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Box Truss Q30 2m".to_string(),
                model_code: Some("BOX-Q30-2M".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Quantity,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(3000),
                cost_price_cents: Some(25000),
                replacement_value_cents: Some(35000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // Insere um registro inicial válido de stock_balance via pool direto do SQLite
    let pool = &app_state.db_pool;
    let sb_id = uuid::Uuid::now_v7().to_string();
    let now = chrono::Utc::now().to_rfc3339();

    eventrent_store_sqlite::sqlx::query(
        "INSERT INTO stock_balance (id, tenant_id, warehouse_id, equipment_model_id, quantity_on_hand, quantity_maintenance, min_quantity, updated_at) VALUES (?, ?, ?, ?, 5, 0, 0, ?)"
    )
    .bind(&sb_id)
    .bind(&owner_session.tenant_id)
    .bind(&wh.id)
    .bind(&model.model.id)
    .bind(&now)
    .execute(pool)
    .await
    .unwrap();

    // 1. Tenta burlar o serviço e forçar UPDATE com quantity_on_hand = -1 diretamente via SQL
    let update_err = eventrent_store_sqlite::sqlx::query(
        "UPDATE stock_balance SET quantity_on_hand = -1 WHERE id = ?",
    )
    .bind(&sb_id)
    .execute(pool)
    .await
    .unwrap_err();

    let msg = update_err.to_string();
    assert!(
        msg.contains("Saldo de estoque não pode ser negativo")
            || msg.contains("CHECK constraint failed"),
        "Trigger/CHECK deve abortar UPDATE direto com saldo negativo: {}",
        msg
    );

    // 2. Tenta burlar o serviço e forçar INSERT com quantity_on_hand = -5 diretamente via SQL
    let insert_err = eventrent_store_sqlite::sqlx::query(
        "INSERT INTO stock_balance (id, tenant_id, warehouse_id, equipment_model_id, quantity_on_hand, quantity_maintenance, min_quantity, updated_at) VALUES (?, ?, ?, ?, -5, 0, 0, ?)"
    )
    .bind(uuid::Uuid::now_v7().to_string())
    .bind(&owner_session.tenant_id)
    .bind(&wh.id)
    .bind("some-dummy-model")
    .bind(&now)
    .execute(pool)
    .await
    .unwrap_err();

    let msg_insert = insert_err.to_string();
    assert!(
        msg_insert.contains("Saldo de estoque não pode ser negativo")
            || msg_insert.contains("CHECK constraint failed"),
        "Trigger/CHECK deve abortar INSERT direto com saldo negativo: {}",
        msg_insert
    );
}

#[tokio::test]
async fn test_inventory_financial_redaction_and_json_serialization_all_roles() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Provisiona sessões para os 4 papéis do sistema
    // A) Financeiro
    let fin_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "finance")
        .await
        .unwrap()
        .expect("Papel finance deve existir");

    let _fin_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Carlos Financeiro".to_string(),
                email: "carlos.fin@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
                role_id: fin_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let fin_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "carlos.fin@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // B) Estoque
    let wh_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "warehouse")
        .await
        .unwrap()
        .expect("Papel warehouse deve existir");

    let _stock_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Marcos Estoquista".to_string(),
                email: "marcos.wh@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
                role_id: wh_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let stock_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "marcos.wh@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // C) Técnico
    let tech_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");

    let _tech_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Lucas Tecnico".to_string(),
                email: "lucas.tech@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
                role_id: tech_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let tech_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "lucas.tech@real.local".to_string(),
                password: "SenhaSegura123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 2. Modelo de Equipamento
    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Painéis de LED".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // Estoque tenta criar modelo com dados financeiros -> FORBIDDEN
    let forbidden_stock_model = app_state
        .services
        .create_equipment_model(
            &stock_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Painel P3.91 Outdoor".to_string(),
                model_code: Some("LED-P391-OUT".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(25000),
                cost_price_cents: Some(300000),
                replacement_value_cents: Some(450000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await;
    assert!(
        matches!(
            forbidden_stock_model,
            Err(eventrent_core::CoreError::Forbidden(_))
        ),
        "Estoquista não pode definir campos financeiros no modelo"
    );

    // Técnico tenta criar modelo -> FORBIDDEN
    let forbidden_tech_model = app_state
        .services
        .create_equipment_model(
            &tech_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Painel P3.91 Outdoor".to_string(),
                model_code: Some("LED-P391-OUT".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(25000),
                cost_price_cents: Some(300000),
                replacement_value_cents: Some(450000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await;
    assert!(
        matches!(
            forbidden_tech_model,
            Err(eventrent_core::CoreError::Forbidden(_))
        ),
        "Técnico não pode criar modelo de equipamento"
    );

    // Proprietário cria legitimamente com valores confidenciais
    let created_model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Painel P3.91 Outdoor".to_string(),
                model_code: Some("LED-P391-OUT".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(25000),
                cost_price_cents: Some(300000),
                replacement_value_cents: Some(450000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model_id = &created_model.model.id;

    // Redação Financeira em Consultas de Modelo & Serialização JSON
    // A) get_equipment_model
    let get_owner = app_state
        .services
        .get_equipment_model(&owner_session, model_id)
        .await
        .unwrap();
    let get_fin = app_state
        .services
        .get_equipment_model(&fin_session, model_id)
        .await
        .unwrap();
    let get_stock = app_state
        .services
        .get_equipment_model(&stock_session, model_id)
        .await
        .unwrap();
    let get_tech = app_state
        .services
        .get_equipment_model(&tech_session, model_id)
        .await
        .unwrap();

    let json_owner = serde_json::to_string(&get_owner).unwrap();
    let json_fin = serde_json::to_string(&get_fin).unwrap();
    let json_stock = serde_json::to_string(&get_stock).unwrap();
    let json_tech = serde_json::to_string(&get_tech).unwrap();

    assert!(json_owner.contains("300000") && json_owner.contains("450000"));
    assert!(json_fin.contains("300000") && json_fin.contains("450000"));
    assert!(!json_stock.contains("300000") && !json_stock.contains("450000"));
    assert!(!json_tech.contains("300000") && !json_tech.contains("450000"));
    assert_eq!(get_stock.model.cost_price_cents, None);
    assert_eq!(get_stock.model.replacement_value_cents, None);
    assert_eq!(get_tech.model.cost_price_cents, None);
    assert_eq!(get_tech.model.replacement_value_cents, None);

    // B) list_equipment_models
    let list_owner = app_state
        .services
        .list_equipment_models(
            &owner_session,
            &eventrent_core::CatalogListFilter::default(),
        )
        .await
        .unwrap();
    let list_fin = app_state
        .services
        .list_equipment_models(&fin_session, &eventrent_core::CatalogListFilter::default())
        .await
        .unwrap();
    let list_stock = app_state
        .services
        .list_equipment_models(
            &stock_session,
            &eventrent_core::CatalogListFilter::default(),
        )
        .await
        .unwrap();
    let list_tech = app_state
        .services
        .list_equipment_models(&tech_session, &eventrent_core::CatalogListFilter::default())
        .await
        .unwrap();

    let json_list_owner = serde_json::to_string(&list_owner).unwrap();
    let json_list_fin = serde_json::to_string(&list_fin).unwrap();
    let json_list_stock = serde_json::to_string(&list_stock).unwrap();
    let json_list_tech = serde_json::to_string(&list_tech).unwrap();

    assert!(json_list_owner.contains("300000") && json_list_owner.contains("450000"));
    assert!(json_list_fin.contains("300000") && json_list_fin.contains("450000"));
    assert!(!json_list_stock.contains("300000") && !json_list_stock.contains("450000"));
    assert!(!json_list_tech.contains("300000") && !json_list_tech.contains("450000"));

    // 3. Unidades Físicas
    let wh = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Redação Financeira".to_string(),
                code: "WH-RDF".to_string(),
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

    // Tentativa de criação de unidade com dados financeiros por Estoque -> FORBIDDEN
    let forbidden_stock_unit = app_state
        .services
        .create_equipment_unit(
            &stock_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model_id.clone(),
                warehouse_id: Some(wh.id.clone()),
                serial_number: Some("SN-LED-FORBIDDEN".to_string()),
                physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
                notes: None,
                acquisition_date: None,
                warranty_expires_at: None,
                acquisition_cost_cents: Some(280000),
                supplier_id: None,
                invoice_number: Some("NF-FORBIDDEN-01".to_string()),
                origin: None,
                return_by: None,
                usage_hours: None,
                location_note: None,
                batch_id: None,
                container_id: None,
            },
        )
        .await;
    assert!(
        matches!(
            forbidden_stock_unit,
            Err(eventrent_core::CoreError::Forbidden(_))
        ),
        "Estoquista não pode definir dados financeiros na unidade"
    );

    // Tentativa de criação de unidade por Técnico -> FORBIDDEN (Técnico não possui inventory:manage)
    let forbidden_tech_unit = app_state
        .services
        .create_equipment_unit(
            &tech_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model_id.clone(),
                warehouse_id: Some(wh.id.clone()),
                serial_number: Some("SN-LED-TECH".to_string()),
                physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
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
        .await;
    assert!(
        matches!(
            forbidden_tech_unit,
            Err(eventrent_core::CoreError::Forbidden(_))
        ),
        "Técnico não pode criar unidades físicas"
    );

    // Criação legítima pelo Proprietário com dados confidenciais
    let created_unit = app_state
        .services
        .create_equipment_unit(
            &owner_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model_id.clone(),
                warehouse_id: Some(wh.id.clone()),
                serial_number: Some("SN-LED-OWNER-001".to_string()),
                physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
                notes: None,
                acquisition_date: None,
                warranty_expires_at: None,
                acquisition_cost_cents: Some(280000),
                supplier_id: None,
                invoice_number: Some("NF-SECRET-99999".to_string()),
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

    assert_eq!(created_unit.acquisition_cost_cents, Some(280000));
    assert_eq!(
        created_unit.invoice_number.as_deref(),
        Some("NF-SECRET-99999")
    );

    // Estoquista tenta alterar campos financeiros via update_equipment_unit -> FORBIDDEN
    let forbidden_stock_update = app_state
        .services
        .update_equipment_unit(
            &stock_session,
            &created_unit.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: created_unit.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: None,
                physical_condition: None,
                notes: None,
                acquisition_date: None,
                warranty_expires_at: None,
                origin: None,
                return_by: None,
                usage_hours: None,
                location_note: None,
                acquisition_cost_cents: Some(310000),
                supplier_id: None,
                invoice_number: None,
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await;
    assert!(
        matches!(
            forbidden_stock_update,
            Err(eventrent_core::CoreError::Forbidden(_))
        ),
        "Estoquista não pode atualizar campos financeiros da unidade"
    );

    // Redação Financeira em Consultas de Unidade & Serialização JSON
    // A) get_equipment_unit
    let get_unit_owner = app_state
        .services
        .get_equipment_unit(&owner_session, &created_unit.id)
        .await
        .unwrap();
    let get_unit_fin = app_state
        .services
        .get_equipment_unit(&fin_session, &created_unit.id)
        .await
        .unwrap();
    let get_unit_stock = app_state
        .services
        .get_equipment_unit(&stock_session, &created_unit.id)
        .await
        .unwrap();
    let get_unit_tech = app_state
        .services
        .get_equipment_unit(&tech_session, &created_unit.id)
        .await
        .unwrap();

    let json_unit_owner = serde_json::to_string(&get_unit_owner).unwrap();
    let json_unit_fin = serde_json::to_string(&get_unit_fin).unwrap();
    let json_unit_stock = serde_json::to_string(&get_unit_stock).unwrap();
    let json_unit_tech = serde_json::to_string(&get_unit_tech).unwrap();

    assert!(json_unit_owner.contains("280000") && json_unit_owner.contains("NF-SECRET-99999"));
    assert!(json_unit_fin.contains("280000") && json_unit_fin.contains("NF-SECRET-99999"));
    assert!(!json_unit_stock.contains("280000") && !json_unit_stock.contains("NF-SECRET-99999"));
    assert!(!json_unit_tech.contains("280000") && !json_unit_tech.contains("NF-SECRET-99999"));
    assert_eq!(get_unit_stock.unit.acquisition_cost_cents, None);
    assert_eq!(get_unit_stock.unit.invoice_number, None);
    assert_eq!(get_unit_tech.unit.acquisition_cost_cents, None);
    assert_eq!(get_unit_tech.unit.invoice_number, None);

    // B) list_equipment_units
    let unit_filter = eventrent_core::domain::inventory::EquipmentUnitFilter {
        equipment_model_id: Some(model_id.clone()),
        warehouse_id: Some(wh.id.clone()),
        status: None,
        search: None,
        active_only: Some(true),
        limit: Some(10),
        cursor: None,
        batch_id: None,
        container_id: None,
    };

    let list_unit_owner = app_state
        .services
        .list_equipment_units(&owner_session, &unit_filter)
        .await
        .unwrap();
    let list_unit_fin = app_state
        .services
        .list_equipment_units(&fin_session, &unit_filter)
        .await
        .unwrap();
    let list_unit_stock = app_state
        .services
        .list_equipment_units(&stock_session, &unit_filter)
        .await
        .unwrap();
    let list_unit_tech = app_state
        .services
        .list_equipment_units(&tech_session, &unit_filter)
        .await
        .unwrap();

    let json_list_u_owner = serde_json::to_string(&list_unit_owner).unwrap();
    let json_list_u_fin = serde_json::to_string(&list_unit_fin).unwrap();
    let json_list_u_stock = serde_json::to_string(&list_unit_stock).unwrap();
    let json_list_u_tech = serde_json::to_string(&list_unit_tech).unwrap();

    assert!(json_list_u_owner.contains("280000") && json_list_u_owner.contains("NF-SECRET-99999"));
    assert!(json_list_u_fin.contains("280000") && json_list_u_fin.contains("NF-SECRET-99999"));
    assert!(
        !json_list_u_stock.contains("280000") && !json_list_u_stock.contains("NF-SECRET-99999")
    );
    assert!(!json_list_u_tech.contains("280000") && !json_list_u_tech.contains("NF-SECRET-99999"));

    // 5. Teste com perfil personalizado e Proprietário baseado estritamente em permissões (R4)
    // 5.1 Perfil customizado COM finance:read e finance:manage (ex: "Auditor Financeiro")
    let custom_auditor_role = app_state
        .services
        .stores
        .roles
        .create(
            &eventrent_core::Role {
                id: "role-custom-auditor".to_string(),
                tenant_id: tenant_id.clone(),
                name: "Auditor Financeiro Custom".to_string(),
                slug: "custom_auditor".to_string(),
                description: None,
                is_system: false,
                created_at: chrono::Utc::now().to_rfc3339(),
                updated_at: chrono::Utc::now().to_rfc3339(),
                deleted_at: None,
                created_by: Some(owner_session.user_id.clone()),
            },
            &[
                "inventory:read".to_string(),
                "inventory:manage".to_string(),
                "catalog:read".to_string(),
                "catalog:manage".to_string(),
                "finance:read".to_string(),
                "finance:manage".to_string(),
            ],
        )
        .await
        .unwrap();

    let _auditor_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Auditor Custom".to_string(),
                email: "auditor.custom@real.local".to_string(),
                password: "SenhaValida123!".to_string(),
                role_id: custom_auditor_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let auditor_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "auditor.custom@real.local".to_string(),
                password: "SenhaValida123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // Auditor customizado com finance:read visualiza campos financeiros normalmente
    let unit_auditor = app_state
        .services
        .get_equipment_unit(&auditor_session, &created_unit.id)
        .await
        .unwrap();
    assert_eq!(unit_auditor.unit.acquisition_cost_cents, Some(280000));
    assert_eq!(
        unit_auditor.unit.invoice_number.as_deref(),
        Some("NF-SECRET-99999")
    );

    let json_auditor = serde_json::to_string(&unit_auditor).unwrap();
    assert!(json_auditor.contains("280000") && json_auditor.contains("NF-SECRET-99999"));

    // Auditor customizado com finance:manage pode alterar campos financeiros
    let update_auditor = app_state
        .services
        .update_equipment_unit(
            &auditor_session,
            &created_unit.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: unit_auditor.unit.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: None,
                physical_condition: None,
                notes: None,
                acquisition_date: None,
                warranty_expires_at: None,
                acquisition_cost_cents: Some(310000),
                supplier_id: None,
                invoice_number: Some("NF-AUDITOR-MOD".to_string()),
                origin: None,
                return_by: None,
                usage_hours: None,
                location_note: None,
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await;
    assert!(
        update_auditor.is_ok(),
        "Auditor com finance:manage pode atualizar dados financeiros"
    );

    // 5.2 Perfil customizado SEM finance:read e SEM finance:manage (ex: "Auxiliar Operacional")
    let custom_aux_role = app_state
        .services
        .stores
        .roles
        .create(
            &eventrent_core::Role {
                id: "role-custom-aux".to_string(),
                tenant_id: tenant_id.clone(),
                name: "Auxiliar Custom".to_string(),
                slug: "custom_aux".to_string(),
                description: None,
                is_system: false,
                created_at: chrono::Utc::now().to_rfc3339(),
                updated_at: chrono::Utc::now().to_rfc3339(),
                deleted_at: None,
                created_by: Some(owner_session.user_id.clone()),
            },
            &[
                "inventory:read".to_string(),
                "inventory:manage".to_string(),
                "catalog:read".to_string(),
            ],
        )
        .await
        .unwrap();

    let _aux_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Auxiliar Custom".to_string(),
                email: "aux.custom@real.local".to_string(),
                password: "SenhaValida123!".to_string(),
                role_id: custom_aux_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let aux_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "aux.custom@real.local".to_string(),
                password: "SenhaValida123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    let unit_aux = app_state
        .services
        .get_equipment_unit(&aux_session, &created_unit.id)
        .await
        .unwrap();
    assert_eq!(unit_aux.unit.acquisition_cost_cents, None);
    assert_eq!(unit_aux.unit.invoice_number, None);

    let json_aux = serde_json::to_string(&unit_aux).unwrap();
    assert!(!json_aux.contains("310000") && !json_aux.contains("NF-AUDITOR-MOD"));

    // Tentativa de alterar campos financeiros por usuário sem finance:manage retorna Forbidden
    let update_aux_err = app_state
        .services
        .update_equipment_unit(
            &aux_session,
            &created_unit.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: unit_aux.unit.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: None,
                physical_condition: None,
                notes: None,
                acquisition_date: None,
                warranty_expires_at: None,
                acquisition_cost_cents: Some(999999),
                supplier_id: None,
                invoice_number: Some("NF-HACK".to_string()),
                origin: None,
                return_by: None,
                usage_hours: None,
                location_note: None,
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(update_aux_err, eventrent_core::CoreError::Forbidden(_)),
        "Tentativa de alterar financeiro sem permissão deve falhar com Forbidden"
    );
}

#[tokio::test]
async fn test_inventory_tuple_cursor_pagination_and_search_escape() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    let wh = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Paginação".to_string(),
                code: "WH-PAG".to_string(),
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

    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Microfonia".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Transmissor Sem Fio".to_string(),
                model_code: Some("TX-WIRELESS".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(8000),
                cost_price_cents: Some(150000),
                replacement_value_cents: Some(250000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // 1. Criação de 15 unidades físicas
    let mut created_unit_ids = Vec::new();
    for i in 1..=15 {
        let serial = if i == 1 {
            "SN%SPECIAL_ONE".to_string()
        } else if i == 2 {
            "SN_SPECIAL_TWO".to_string()
        } else {
            format!("SN-STD-{i:03}")
        };

        let u = app_state
            .services
            .create_equipment_unit(
                &owner_session,
                &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                    equipment_model_id: model.model.id.clone(),
                    warehouse_id: Some(wh.id.clone()),
                    serial_number: Some(serial),
                    physical_condition: Some(
                        eventrent_core::domain::inventory::PhysicalCondition::New,
                    ),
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
        created_unit_ids.push(u.id);
    }

    // 2. Paginação estável de 5 em 5 itens usando cursor base64 tupla (patrimony_tag, id)
    let mut paginated_ids = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages_count = 0;

    loop {
        let page = app_state
            .services
            .list_equipment_units(
                &owner_session,
                &eventrent_core::domain::inventory::EquipmentUnitFilter {
                    equipment_model_id: Some(model.model.id.clone()),
                    warehouse_id: Some(wh.id.clone()),
                    status: None,
                    search: None,
                    active_only: Some(true),
                    limit: Some(5),
                    cursor: cursor.clone(),
                    batch_id: None,
                    container_id: None,
                },
            )
            .await
            .unwrap();

        pages_count += 1;
        for item in &page.items {
            paginated_ids.push(item.unit.id.clone());
        }

        if !page.has_more || page.next_cursor.is_none() {
            break;
        }
        cursor = page.next_cursor;
    }

    assert_eq!(
        pages_count, 3,
        "Devem ser exatamente 3 páginas de 5 itens para 15 unidades"
    );
    assert_eq!(
        paginated_ids.len(),
        15,
        "Total de unidades paginadas deve ser exatamente 15"
    );
    assert_eq!(
        paginated_ids, created_unit_ids,
        "A ordem e conjunto de unidades paginadas por tupla deve ser idêntica e sem duplicatas"
    );

    // 3. Validação de Escape de Metacaracteres LIKE: '%' e '_'
    // Busca por "SN%" literal deve encontrar apenas "SN%SPECIAL_ONE"
    let search_percent = app_state
        .services
        .list_equipment_units(
            &owner_session,
            &eventrent_core::domain::inventory::EquipmentUnitFilter {
                equipment_model_id: Some(model.model.id.clone()),
                warehouse_id: Some(wh.id.clone()),
                status: None,
                search: Some("SN%".to_string()),
                active_only: Some(true),
                limit: Some(50),
                cursor: None,
                batch_id: None,
                container_id: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(search_percent.items.len(), 1);
    assert_eq!(
        search_percent.items[0].unit.serial_number.as_deref(),
        Some("SN%SPECIAL_ONE")
    );

    // Busca por "SPECIAL_TWO" literal deve encontrar apenas "SN_SPECIAL_TWO"
    let search_underscore = app_state
        .services
        .list_equipment_units(
            &owner_session,
            &eventrent_core::domain::inventory::EquipmentUnitFilter {
                equipment_model_id: Some(model.model.id.clone()),
                warehouse_id: Some(wh.id.clone()),
                status: None,
                search: Some("SPECIAL_TWO".to_string()),
                active_only: Some(true),
                limit: Some(50),
                cursor: None,
                batch_id: None,
                container_id: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(search_underscore.items.len(), 1);
    assert_eq!(
        search_underscore.items[0].unit.serial_number.as_deref(),
        Some("SN_SPECIAL_TWO")
    );

    // 4. Validação de Limites de Busca e Limite de Itens
    // A) Mais de 8 palavras na busca -> Validation
    let err_words = app_state
        .services
        .list_equipment_units(
            &owner_session,
            &eventrent_core::domain::inventory::EquipmentUnitFilter {
                equipment_model_id: None,
                warehouse_id: None,
                status: None,
                search: Some("um dois tres quatro cinco seis sete oito nove".to_string()),
                active_only: None,
                limit: None,
                cursor: None,
                batch_id: None,
                container_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err_words,
        eventrent_core::CoreError::Validation(_)
    ));

    // B) Mais de 100 caracteres na busca -> Validation
    let long_search = "a".repeat(101);
    let err_chars = app_state
        .services
        .list_equipment_units(
            &owner_session,
            &eventrent_core::domain::inventory::EquipmentUnitFilter {
                equipment_model_id: None,
                warehouse_id: None,
                status: None,
                search: Some(long_search),
                active_only: None,
                limit: None,
                cursor: None,
                batch_id: None,
                container_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err_chars,
        eventrent_core::CoreError::Validation(_)
    ));

    // C) Limit superior a 500 -> Validation
    let err_limit = app_state
        .services
        .list_equipment_units(
            &owner_session,
            &eventrent_core::domain::inventory::EquipmentUnitFilter {
                equipment_model_id: None,
                warehouse_id: None,
                status: None,
                search: None,
                active_only: None,
                limit: Some(501),
                cursor: None,
                batch_id: None,
                container_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err_limit,
        eventrent_core::CoreError::Validation(_)
    ));
}

#[tokio::test]
async fn test_inventory_default_warehouse_transactional_guarantees_and_block_rules() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. O tenant já possui um depósito padrão inicial (criado no setup/seed)
    let default_initial = app_state
        .services
        .stores
        .inventory
        .get_default_warehouse(&owner_session.tenant_id)
        .await
        .unwrap()
        .expect("Tenant deve possuir um depósito padrão inicial");
    assert!(default_initial.is_default);
    assert!(default_initial.active);

    // 2. Criar depósito secundário B
    let wh_b = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Secundário B".to_string(),
                code: "DEP-SEC-B".to_string(),
                description: Some("Depósito auxiliar para testes".to_string()),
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
    assert!(!wh_b.is_default);

    // 3. Tentativa de inativar o depósito padrão deve falhar com Conflict
    let inactivate_default_err = app_state
        .services
        .update_warehouse(
            &owner_session,
            &default_initial.id,
            &eventrent_core::domain::inventory::UpdateWarehouseInput {
                expected_updated_at: default_initial.updated_at.clone(),
                name: default_initial.name.clone(),
                code: default_initial.code.clone(),
                description: default_initial.description.clone(),
                address_line1: default_initial.address_line1.clone(),
                address_line2: default_initial.address_line2.clone(),
                city: default_initial.city.clone(),
                state: default_initial.state.clone(),
                postal_code: default_initial.postal_code.clone(),
                active: Some(false),
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            inactivate_default_err,
            eventrent_core::CoreError::Conflict(_)
        ),
        "Inativar depósito padrão deve retornar Conflict"
    );

    // 4. Tentativa de excluir o depósito padrão deve falhar com Conflict
    let delete_default_err = app_state
        .services
        .delete_warehouse(&owner_session, &default_initial.id)
        .await
        .unwrap_err();
    assert!(
        matches!(delete_default_err, eventrent_core::CoreError::Conflict(_)),
        "Excluir depósito padrão deve retornar Conflict"
    );

    // 5. Troca atômica de depósito padrão para B
    app_state
        .services
        .set_default_warehouse(&owner_session, &wh_b.id)
        .await
        .unwrap();

    let new_default = app_state
        .services
        .stores
        .inventory
        .get_default_warehouse(&owner_session.tenant_id)
        .await
        .unwrap()
        .expect("Tenant deve continuar tendo um depósito padrão");
    assert_eq!(new_default.id, wh_b.id);
    assert!(new_default.is_default);

    // O depósito inicial não é mais padrão
    let initial_wh_refreshed = app_state
        .services
        .get_warehouse(&owner_session, &default_initial.id)
        .await
        .unwrap();
    assert!(!initial_wh_refreshed.is_default);

    // 6. Idempotência ao definir B novamente como padrão
    app_state
        .services
        .set_default_warehouse(&owner_session, &wh_b.id)
        .await
        .unwrap();

    // 7. Tentativa de definir depósito inativo como padrão deve falhar com Validation
    let wh_inactive = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Inativo Teste".to_string(),
                code: "DEP-INAT".to_string(),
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

    // Inativa o depósito wh_inactive
    app_state
        .services
        .update_warehouse(
            &owner_session,
            &wh_inactive.id,
            &eventrent_core::domain::inventory::UpdateWarehouseInput {
                expected_updated_at: wh_inactive.updated_at.clone(),
                name: wh_inactive.name.clone(),
                code: wh_inactive.code.clone(),
                description: None,
                address_line1: None,
                address_line2: None,
                city: None,
                state: None,
                postal_code: None,
                active: Some(false),
            },
        )
        .await
        .unwrap();

    let set_inactive_err = app_state
        .services
        .set_default_warehouse(&owner_session, &wh_inactive.id)
        .await
        .unwrap_err();
    assert!(
        matches!(set_inactive_err, eventrent_core::CoreError::Validation(_)),
        "Definir depósito inativo como padrão deve retornar Validation"
    );

    // 8. Criar categoria e modelo para testar bloqueio de exclusão com unidades e com saldo
    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Iluminação R6 Test".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model_unit = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Par LED R6 Test".to_string(),
                model_code: Some("LED-R6-01".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(8000),
                cost_price_cents: None,
                replacement_value_cents: None,
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // 8.1 Depósito C com unidade física vinculada não pode ser excluído
    let wh_c = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito C Com Unidades".to_string(),
                code: "DEP-C-UN".to_string(),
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

    let _unit = app_state
        .services
        .create_equipment_unit(
            &owner_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model_unit.model.id.clone(),
                warehouse_id: Some(wh_c.id.clone()),
                serial_number: Some("SN-R6-C01".to_string()),
                physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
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

    let del_c_err = app_state
        .services
        .delete_warehouse(&owner_session, &wh_c.id)
        .await
        .unwrap_err();
    assert!(
        matches!(del_c_err, eventrent_core::CoreError::Conflict(_)),
        "Excluir depósito com unidades vinculadas deve retornar Conflict"
    );

    // 8.2 Depósito D com saldo quantitativo não pode ser excluído
    let model_bulk = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Cabo DMX Bulk R6".to_string(),
                model_code: Some("CABO-DMX-R6".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Quantity,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(1000),
                cost_price_cents: None,
                replacement_value_cents: None,
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let wh_d = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito D Com Saldo".to_string(),
                code: "DEP-D-BAL".to_string(),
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

    app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: model_bulk.model.id.clone(),
                from_warehouse_id: None,
                to_warehouse_id: Some(wh_d.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::PurchaseIn,
                quantity: 10,
                reason: "Entrada de estoque bulk".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    let del_d_err = app_state
        .services
        .delete_warehouse(&owner_session, &wh_d.id)
        .await
        .unwrap_err();
    assert!(
        matches!(del_d_err, eventrent_core::CoreError::Conflict(_)),
        "Excluir depósito com saldo de estoque deve retornar Conflict"
    );
}

#[tokio::test]
async fn test_inventory_task0_unit_lifecycle_restrictions_and_comprehensive_reconciliation() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Depósitos
    let wh1 = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Alfa".to_string(),
                code: "ALF".to_string(),
                description: None,
                address_line1: None,
                address_line2: None,
                city: None,
                state: None,
                postal_code: None,
                is_default: Some(true),
            },
        )
        .await
        .unwrap();

    let wh2 = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Beta".to_string(),
                code: "BET".to_string(),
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

    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Áudio Pro".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model_serial = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Microfone Sem Fio Beta58".to_string(),
                model_code: Some("BETA-58".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(5000),
                cost_price_cents: Some(150000),
                replacement_value_cents: Some(200000),
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    // 2. Criação de unidade 1 para teste de baixa (decommissioned é somente leitura)
    let u1 = app_state
        .services
        .create_equipment_unit(
            &owner_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model_serial.model.id.clone(),
                warehouse_id: Some(wh1.id.clone()),
                serial_number: Some("SN-U1".to_string()),
                physical_condition: Some(
                    eventrent_core::domain::inventory::PhysicalCondition::Good,
                ),
                notes: Some("Unidade 1".to_string()),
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

    let u1_decom = app_state
        .services
        .decommission_equipment_unit(
            &owner_session,
            &u1.id,
            &eventrent_core::domain::inventory::DecommissionEquipmentUnitInput {
                expected_updated_at: u1.updated_at.clone(),
                reason: "Quebra total irrecuperável".to_string(),
            },
        )
        .await
        .unwrap();

    // Tentar atualizar qualquer dado de u1_decom DEVE falhar com Conflict
    let update_decom_err = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u1_decom.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u1_decom.updated_at.clone(),
                warehouse_id: Some(wh2.id.clone()),
                serial_number: None,
                status: None,
                physical_condition: None,
                notes: Some("Tentando alterar unidade baixada".to_string()),
                acquisition_date: None,
                warranty_expires_at: None,
                acquisition_cost_cents: None,
                supplier_id: None,
                invoice_number: None,
                origin: None,
                return_by: None,
                usage_hours: None,
                location_note: None,
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(update_decom_err, eventrent_core::CoreError::Conflict(_)),
        "Qualquer update em unidade baixada deve retornar Conflict"
    );

    // 3. Criação de unidade 2 para teste de unidade perdida (lost)
    let u2 = app_state
        .services
        .create_equipment_unit(
            &owner_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model_serial.model.id.clone(),
                warehouse_id: Some(wh1.id.clone()),
                serial_number: Some("SN-U2".to_string()),
                physical_condition: Some(
                    eventrent_core::domain::inventory::PhysicalCondition::Good,
                ),
                notes: Some("Unidade 2".to_string()),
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

    let u2_lost = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: Some(eventrent_core::domain::inventory::UnitStatus::Lost),
                physical_condition: None,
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
                active: None,
                status_change_reason: Some("Extraviado em evento".to_string()),
                container_id: None,
            },
        )
        .await
        .unwrap();

    // 3.1. Tentativa de mudar depósito de unidade lost DEVE FALHAR
    let move_lost_err = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_lost.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_lost.updated_at.clone(),
                warehouse_id: Some(wh2.id.clone()),
                serial_number: None,
                status: None,
                physical_condition: None,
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
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(move_lost_err, eventrent_core::CoreError::Validation(_)),
        "Mudar depósito de unidade perdida deve falhar com Validation"
    );

    // 3.2. Tentativa de mudar status de lost para Maintenance DEVE FALHAR
    let lost_to_maint_err = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_lost.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_lost.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: Some(eventrent_core::domain::inventory::UnitStatus::Maintenance),
                physical_condition: None,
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
                active: None,
                status_change_reason: Some("Tentativa inválida".to_string()),
                container_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(lost_to_maint_err, eventrent_core::CoreError::Validation(_)),
        "Transição de lost para maintenance deve falhar"
    );

    // 3.3. Edição de observações enquanto lost: PERMITIDO
    let u2_notes_updated = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_lost.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_lost.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: None,
                physical_condition: None,
                notes: Some("B.O. registrado na delegacia".to_string()),
                acquisition_date: None,
                warranty_expires_at: None,
                acquisition_cost_cents: None,
                supplier_id: None,
                invoice_number: None,
                origin: None,
                return_by: None,
                usage_hours: None,
                location_note: None,
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        u2_notes_updated.notes.as_deref(),
        Some("B.O. registrado na delegacia")
    );

    // 3.4. Recuperação (lost -> available com justificativa): PERMITIDO
    let u2_recovered = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_notes_updated.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_notes_updated.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: Some(eventrent_core::domain::inventory::UnitStatus::Available),
                physical_condition: None,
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
                active: None,
                status_change_reason: Some("Encontrado na caixa de retorno de cabos".to_string()),
                container_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        u2_recovered.status,
        eventrent_core::domain::inventory::UnitStatus::Available
    );

    // 4. Mudança de depósito permitida para available, maintenance e damaged
    // 4.1. u2_recovered agora é available -> move para wh2
    let u2_transferred = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_recovered.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_recovered.updated_at.clone(),
                warehouse_id: Some(wh2.id.clone()),
                serial_number: None,
                status: None,
                physical_condition: None,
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
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(u2_transferred.warehouse_id, wh2.id);

    // 4.2. Coloca em maintenance e move para wh1
    let u2_maint = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_transferred.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_transferred.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: Some(eventrent_core::domain::inventory::UnitStatus::Maintenance),
                physical_condition: None,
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
                active: None,
                status_change_reason: Some("Revisão de conectores".to_string()),
                container_id: None,
            },
        )
        .await
        .unwrap();

    let u2_maint_moved = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_maint.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_maint.updated_at.clone(),
                warehouse_id: Some(wh1.id.clone()),
                serial_number: None,
                status: None,
                physical_condition: None,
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
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(u2_maint_moved.warehouse_id, wh1.id);

    // 4.3. Coloca em damaged e move para wh2
    let u2_damaged = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_maint_moved.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_maint_moved.updated_at.clone(),
                warehouse_id: None,
                serial_number: None,
                status: Some(eventrent_core::domain::inventory::UnitStatus::Damaged),
                physical_condition: None,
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
                active: None,
                status_change_reason: Some("Dano constatado".to_string()),
                container_id: None,
            },
        )
        .await
        .unwrap();

    let u2_damaged_moved = app_state
        .services
        .update_equipment_unit(
            &owner_session,
            &u2_damaged.id,
            &eventrent_core::domain::inventory::UpdateEquipmentUnitInput {
                expected_updated_at: u2_damaged.updated_at.clone(),
                warehouse_id: Some(wh2.id.clone()),
                serial_number: None,
                status: None,
                physical_condition: None,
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
                active: None,
                status_change_reason: None,
                container_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(u2_damaged_moved.warehouse_id, wh2.id);

    // 5. Exclusão por engano (<24h) de unidade recém cadastrada
    let u_accidental = app_state
        .services
        .create_equipment_unit(
            &owner_session,
            &eventrent_core::domain::inventory::CreateEquipmentUnitInput {
                equipment_model_id: model_serial.model.id.clone(),
                warehouse_id: Some(wh1.id.clone()),
                serial_number: Some("SN-ACCIDENTAL".to_string()),
                physical_condition: Some(eventrent_core::domain::inventory::PhysicalCondition::New),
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

    app_state
        .services
        .delete_equipment_unit(&owner_session, &u_accidental.id)
        .await
        .unwrap();

    // 6. Conciliação Matemática Rigorosa em wh1 e wh2
    for wh in [&wh1, &wh2] {
        let bal = app_state
            .services
            .get_stock_balance(&owner_session, &wh.id, &model_serial.model.id)
            .await
            .unwrap();

        let movs = app_state
            .services
            .list_stock_movements(
                &owner_session,
                &eventrent_core::domain::inventory::StockMovementFilter {
                    equipment_model_id: Some(model_serial.model.id.clone()),
                    equipment_unit_id: None,
                    warehouse_id: Some(wh.id.clone()),
                    movement_type: None,
                    limit: Some(500),
                },
            )
            .await
            .unwrap();

        let mut ledger_on_hand = 0i64;
        let mut ledger_maintenance = 0i64;
        for m in &movs {
            let eff = eventrent_core::domain::inventory::calculate_stock_balance_effect(
                m.movement_type,
                m.quantity,
                m.from_warehouse_id.as_deref() == Some(&wh.id),
                m.to_warehouse_id.as_deref() == Some(&wh.id),
                m.previous_unit_status,
                m.new_unit_status,
            );
            if m.from_warehouse_id.as_deref() == Some(&wh.id) {
                ledger_on_hand += eff.from_on_hand_delta;
                ledger_maintenance += eff.from_maintenance_delta;
            }
            if m.to_warehouse_id.as_deref() == Some(&wh.id) {
                ledger_on_hand += eff.to_on_hand_delta;
                ledger_maintenance += eff.to_maintenance_delta;
            }
        }

        assert_eq!(
            bal.quantity_on_hand, ledger_on_hand,
            "Saldo quantity_on_hand deve ser idêntico ao livro-razão no depósito {}",
            wh.code
        );
        assert_eq!(
            bal.quantity_maintenance, ledger_maintenance,
            "Saldo quantity_maintenance deve ser idêntico ao livro-razão no depósito {}",
            wh.code
        );

        let units_in_wh = app_state
            .services
            .list_equipment_units(
                &owner_session,
                &eventrent_core::domain::inventory::EquipmentUnitFilter {
                    equipment_model_id: Some(model_serial.model.id.clone()),
                    warehouse_id: Some(wh.id.clone()),
                    status: None,
                    search: None,
                    active_only: Some(true),
                    limit: Some(500),
                    cursor: None,
                    batch_id: None,
                    container_id: None,
                },
            )
            .await
            .unwrap();

        let physical_on_hand = units_in_wh
            .items
            .iter()
            .filter(|u| {
                matches!(
                    u.unit.status,
                    eventrent_core::domain::inventory::UnitStatus::Available
                        | eventrent_core::domain::inventory::UnitStatus::Maintenance
                        | eventrent_core::domain::inventory::UnitStatus::Damaged
                )
            })
            .count() as i64;

        let physical_maintenance = units_in_wh
            .items
            .iter()
            .filter(|u| u.unit.status == eventrent_core::domain::inventory::UnitStatus::Maintenance)
            .count() as i64;

        assert_eq!(
            bal.quantity_on_hand, physical_on_hand,
            "Saldo quantity_on_hand deve coincidir com contagem de unidades ativas físicas no depósito {}",
            wh.code
        );
        assert_eq!(
            bal.quantity_maintenance, physical_maintenance,
            "Saldo quantity_maintenance deve coincidir com contagem em manutenção no depósito {}",
            wh.code
        );
    }
}

#[tokio::test]
async fn test_inventory_task0_record_stock_movement_restricted_to_quantity_models() {
    let (app_state, _guard, _tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Iluminação Robótica".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let serial_model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Moving Light 7R Serializado".to_string(),
                model_code: Some("MV-7R".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Serialized,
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
                cost_price_cents: None,
                replacement_value_cents: None,
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let bulk_model = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Fita Hellermann Quantidade".to_string(),
                model_code: Some("FITA-HL".to_string()),
                sku: None,
                ean: None,
                ncm: None,
                description: None,
                control_mode: eventrent_core::ControlMode::Quantity,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: false,
                units_per_case: None,
                daily_rate_cents: Some(500),
                cost_price_cents: None,
                replacement_value_cents: None,
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let wh = app_state
        .services
        .create_warehouse(
            &owner_session,
            &eventrent_core::domain::inventory::CreateWarehouseInput {
                name: "Depósito Geral Quantidade".to_string(),
                code: "WH-QTY-01".to_string(),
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

    // 1. Tentar record_stock_movement com modelo serializado deve FALHAR categoricamente com CoreError::Validation
    let err_serial = app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: serial_model.model.id.clone(),
                from_warehouse_id: None,
                to_warehouse_id: Some(wh.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::PurchaseIn,
                quantity: 1,
                reason: "Tentativa indevida de movimentação manual em modelo serializado"
                    .to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap_err();

    match err_serial {
        eventrent_core::CoreError::Validation(msg) => {
            assert!(
                msg.contains("Movimentações manuais são permitidas apenas para modelos de controle por quantidade"),
                "Mensagem de erro deve indicar que movimentações manuais são exclusivas para modelos quantity: {}",
                msg
            );
        }
        other => panic!("Esperado CoreError::Validation, recebido: {:?}", other),
    }

    // 2. Chamar record_stock_movement com modelo quantity deve TER SUCESSO
    let mov_qty = app_state
        .services
        .record_stock_movement(
            &owner_session,
            &eventrent_core::domain::inventory::RecordStockMovementInput {
                equipment_model_id: bulk_model.model.id.clone(),
                from_warehouse_id: None,
                to_warehouse_id: Some(wh.id.clone()),
                movement_type: eventrent_core::domain::inventory::StockMovementType::PurchaseIn,
                quantity: 50,
                reason: "Entrada legítima de 50 unidades de modelo por quantidade".to_string(),
                reference_id: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(mov_qty.quantity, 50);

    let bal = app_state
        .services
        .get_stock_balance(&owner_session, &wh.id, &bulk_model.model.id)
        .await
        .unwrap();
    assert_eq!(bal.quantity_on_hand, 50);
}

#[tokio::test]
async fn test_catalog_task0_sanitize_model_financials_json_serialization_all_roles() {
    let (app_state, _guard, tenant_id, owner_session, _db_path) = setup_real_app_state().await;

    // 1. Setup de usuários e sessões para os 4 perfis
    let fin_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "finance")
        .await
        .unwrap()
        .expect("Papel finance deve existir");

    let _fin_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Felipe Financeiro".to_string(),
                email: "felipe.fin@task03.local".to_string(),
                password: "SenhaForte123!".to_string(),
                role_id: fin_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let fin_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "felipe.fin@task03.local".to_string(),
                password: "SenhaForte123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    let wh_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "warehouse")
        .await
        .unwrap()
        .expect("Papel warehouse deve existir");

    let _stock_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Eduardo Estoquista".to_string(),
                email: "eduardo.wh@task03.local".to_string(),
                password: "SenhaForte123!".to_string(),
                role_id: wh_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let stock_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "eduardo.wh@task03.local".to_string(),
                password: "SenhaForte123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    let tech_role = app_state
        .services
        .stores
        .roles
        .find_by_slug(&tenant_id, "technician")
        .await
        .unwrap()
        .expect("Papel technician deve existir");

    let _tech_user = app_state
        .services
        .create_user(
            &owner_session,
            &CreateUserInput {
                name: "Tiago Tecnico".to_string(),
                email: "tiago.tech@task03.local".to_string(),
                password: "SenhaForte123!".to_string(),
                role_id: tech_role.id.clone(),
            },
        )
        .await
        .unwrap();

    let tech_session = app_state
        .services
        .login(
            &tenant_id,
            &LoginInput {
                email: "tiago.tech@task03.local".to_string(),
                password: "SenhaForte123!".to_string(),
            },
            &LoginPolicy::default(),
            30,
        )
        .await
        .unwrap();

    // 2. Criação de Categoria e Modelo com dados financeiros confidenciais pelo Proprietário
    let cat = app_state
        .services
        .create_category(
            &owner_session,
            &eventrent_core::domain::catalog::CreateCategoryInput {
                name: "Projetores Laser".to_string(),
                parent_id: None,
                description: None,
                active: true,
                sort_order: 1,
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model_created = app_state
        .services
        .create_equipment_model(
            &owner_session,
            &eventrent_core::CreateEquipmentModelInput {
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Projetor Laser 15k Lumens".to_string(),
                model_code: Some("PRJ-15K".to_string()),
                sku: Some("SKU-PRJ-15K".to_string()),
                ean: None,
                ncm: None,
                description: Some("Projetor de altíssimo brilho para arenas".to_string()),
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: true,
                units_per_case: Some(1),
                daily_rate_cents: Some(85000),
                cost_price_cents: Some(3000000), // R$ 30.000,00
                replacement_value_cents: Some(4500000), // R$ 45.000,00
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    let model_id = &model_created.model.id;

    // 3. Teste por Perfil: get_equipment_model e serialização JSON
    // A) Proprietário (tem finance:read): deve ver todos os valores
    let m_owner = app_state
        .services
        .get_equipment_model(&owner_session, model_id)
        .await
        .unwrap();
    assert_eq!(m_owner.model.cost_price_cents, Some(3000000));
    assert_eq!(m_owner.model.replacement_value_cents, Some(4500000));
    let json_owner = serde_json::to_string(&m_owner).unwrap();
    assert!(
        json_owner.contains("3000000") && json_owner.contains("4500000"),
        "JSON do proprietário deve conter os valores financeiros"
    );

    // B) Financeiro (tem finance:read): deve ver todos os valores
    let m_fin = app_state
        .services
        .get_equipment_model(&fin_session, model_id)
        .await
        .unwrap();
    assert_eq!(m_fin.model.cost_price_cents, Some(3000000));
    assert_eq!(m_fin.model.replacement_value_cents, Some(4500000));
    let json_fin = serde_json::to_string(&m_fin).unwrap();
    assert!(
        json_fin.contains("3000000") && json_fin.contains("4500000"),
        "JSON do financeiro deve conter os valores financeiros"
    );

    // C) Estoquista (NÃO tem finance:read): campos devem ser sanitizados para None e null no JSON
    let m_stock = app_state
        .services
        .get_equipment_model(&stock_session, model_id)
        .await
        .unwrap();
    assert_eq!(
        m_stock.model.cost_price_cents, None,
        "cost_price_cents deve ser None para o estoquista"
    );
    assert_eq!(
        m_stock.model.replacement_value_cents, None,
        "replacement_value_cents deve ser None para o estoquista"
    );
    let json_stock = serde_json::to_string(&m_stock).unwrap();
    assert!(
        !json_stock.contains("3000000") && !json_stock.contains("4500000"),
        "JSON do estoquista JAMAIS deve conter valores confidenciais de custo ou reposição: {}",
        json_stock
    );
    let val_stock: serde_json::Value = serde_json::from_str(&json_stock).unwrap();
    assert!(
        val_stock["model"]["cost_price_cents"].is_null(),
        "Campo cost_price_cents no JSON do estoquista deve ser nulo"
    );
    assert!(
        val_stock["model"]["replacement_value_cents"].is_null(),
        "Campo replacement_value_cents no JSON do estoquista deve ser nulo"
    );

    // D) Técnico (NÃO tem finance:read): campos devem ser sanitizados para None e null no JSON
    let m_tech = app_state
        .services
        .get_equipment_model(&tech_session, model_id)
        .await
        .unwrap();
    assert_eq!(
        m_tech.model.cost_price_cents, None,
        "cost_price_cents deve ser None para o técnico"
    );
    assert_eq!(
        m_tech.model.replacement_value_cents, None,
        "replacement_value_cents deve ser None para o técnico"
    );
    let json_tech = serde_json::to_string(&m_tech).unwrap();
    assert!(
        !json_tech.contains("3000000") && !json_tech.contains("4500000"),
        "JSON do técnico JAMAIS deve conter valores confidenciais de custo ou reposição: {}",
        json_tech
    );
    let val_tech: serde_json::Value = serde_json::from_str(&json_tech).unwrap();
    assert!(
        val_tech["model"]["cost_price_cents"].is_null(),
        "Campo cost_price_cents no JSON do técnico deve ser nulo"
    );
    assert!(
        val_tech["model"]["replacement_value_cents"].is_null(),
        "Campo replacement_value_cents no JSON do técnico deve ser nulo"
    );

    // 4. Teste por Perfil: list_equipment_models e serialização JSON
    let list_owner = app_state
        .services
        .list_equipment_models(
            &owner_session,
            &eventrent_core::CatalogListFilter {
                query: Some("Projetor Laser".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let json_list_owner = serde_json::to_string(&list_owner).unwrap();
    assert!(json_list_owner.contains("3000000"));

    let list_stock = app_state
        .services
        .list_equipment_models(
            &stock_session,
            &eventrent_core::CatalogListFilter {
                query: Some("Projetor Laser".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let json_list_stock = serde_json::to_string(&list_stock).unwrap();
    assert!(
        !json_list_stock.contains("3000000") && !json_list_stock.contains("4500000"),
        "Listagem serializada em JSON para estoquista não deve conter valores financeiros"
    );

    let list_tech = app_state
        .services
        .list_equipment_models(
            &tech_session,
            &eventrent_core::CatalogListFilter {
                query: Some("Projetor Laser".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let json_list_tech = serde_json::to_string(&list_tech).unwrap();
    assert!(
        !json_list_tech.contains("3000000") && !json_list_tech.contains("4500000"),
        "Listagem serializada em JSON para técnico não deve conter valores financeiros"
    );

    // 5. Teste de update_equipment_model: retorno sanitizado para quem não tem finance:read
    let updated_by_stock = app_state
        .services
        .update_equipment_model(
            &stock_session,
            model_id,
            &eventrent_core::domain::catalog::UpdateEquipmentModelInput {
                expected_updated_at: model_created.model.updated_at.clone(),
                category_id: cat.id.clone(),
                brand_id: None,
                name: "Projetor Laser 15k Lumens (Revisado)".to_string(),
                model_code: Some("PRJ-15K-REV".to_string()),
                sku: Some("SKU-PRJ-15K".to_string()),
                ean: None,
                ncm: None,
                description: Some("Descrição atualizada pelo estoque".to_string()),
                control_mode: eventrent_core::ControlMode::Serialized,
                weight_kg: None,
                length_cm: None,
                width_cm: None,
                height_cm: None,
                power_watts: None,
                voltage: None,
                amperage: None,
                requires_case: true,
                units_per_case: Some(1),
                daily_rate_cents: Some(85000),
                cost_price_cents: None,
                replacement_value_cents: None,
                active: true,
                attribute_values: vec![],
                label_code: None,
                label_pattern: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(
        updated_by_stock.model.cost_price_cents, None,
        "Retorno de update_equipment_model para estoque deve estar sanitizado"
    );
    assert_eq!(
        updated_by_stock.model.replacement_value_cents, None,
        "Retorno de update_equipment_model para estoque deve estar sanitizado"
    );
    let json_updated_stock = serde_json::to_string(&updated_by_stock).unwrap();
    assert!(
        !json_updated_stock.contains("3000000") && !json_updated_stock.contains("4500000"),
        "JSON retornado ao estoque no update não deve expor valores financeiros confidenciais"
    );
}
