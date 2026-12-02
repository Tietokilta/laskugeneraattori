use axum::http::StatusCode;
use axum_test::TestServer;
use laskugeneraattori::{api::app, state};

fn setup_test_env() {
    std::env::set_var("MAILGUN_DISABLE", "true");
    std::env::set_var("ALLOWED_ORIGINS", "http://localhost:3000");
    std::env::set_var("CMS_URL", "http://localhost:1");
}

#[tokio::test]
async fn health() {
    setup_test_env();
    let app = app().with_state(state::new().await);
    let server = TestServer::new(app).unwrap();

    let response = server.get("/health").await;

    response.assert_status(StatusCode::OK);
    let header = response.header("x-git-commit-sha");
    let header = header.to_str().unwrap();
    // The deploy check compares the header with the commit it deployed, so it
    // has to carry the whole value that ends the body, not a shortened one
    let body = response.text();
    assert_eq!(body.split(' ').next_back().unwrap().trim(), header);
}
