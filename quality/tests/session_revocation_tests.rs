use quality::{quick_create_user, quick_onboard_user, quick_setup_admin, setup_api_test_env};

fn status_of(url: &str, jwt: &str) -> u16 {
    let resp = ureq::post(&format!("{}/api/v1/process/list", url))
        .set("Authorization", &format!("Bearer {}", jwt))
        .send_json(serde_json::json!({}));
    match resp {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("transport error: {:?}", e),
    }
}

#[tokio::test]
async fn test_password_reset_revokes_tokens_issued_before_it() {
    let env = setup_api_test_env().await;
    let url = env.server_url();
    let admin_jwt = quick_setup_admin(&env);
    quick_create_user(&env, &admin_jwt, "victim@sesstest.test", "A", "301");

    let stolen_jwt = quick_onboard_user(&env, "victim@sesstest.test", "password123");
    assert_eq!(status_of(&url, &stolen_jwt), 200);

    let fresh_jwt = quick_onboard_user(&env, "victim@sesstest.test", "new-password456");

    assert_eq!(
        status_of(&url, &stolen_jwt),
        401,
        "a token issued before the password reset must stop working"
    );
    assert_eq!(status_of(&url, &fresh_jwt), 200);
}

#[tokio::test]
async fn test_password_reset_only_revokes_that_users_tokens() {
    let env = setup_api_test_env().await;
    let url = env.server_url();
    let admin_jwt = quick_setup_admin(&env);
    quick_create_user(&env, &admin_jwt, "resetter@sesstest.test", "A", "302");
    quick_create_user(&env, &admin_jwt, "bystander@sesstest.test", "A", "303");

    let bystander_jwt = quick_onboard_user(&env, "bystander@sesstest.test", "password123");
    quick_onboard_user(&env, "resetter@sesstest.test", "password123");
    quick_onboard_user(&env, "resetter@sesstest.test", "another-pass789");

    assert_eq!(status_of(&url, &bystander_jwt), 200);
    assert_eq!(status_of(&url, &admin_jwt), 200);
}

#[tokio::test]
async fn test_requesting_a_reset_link_without_using_it_keeps_sessions_alive() {
    let env = setup_api_test_env().await;
    let url = env.server_url();
    let admin_jwt = quick_setup_admin(&env);
    quick_create_user(&env, &admin_jwt, "lurker@sesstest.test", "A", "304");
    let jwt = quick_onboard_user(&env, "lurker@sesstest.test", "password123");

    ureq::post(&format!("{}/api/v1/forgot-password", url))
        .send_json(serde_json::json!({ "email": "lurker@sesstest.test" }))
        .unwrap();

    assert_eq!(
        status_of(&url, &jwt),
        200,
        "anyone can request a link for any email; only completing the reset may end sessions"
    );
}
