use serde_json::Value;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// In-process HTTP mock server used by gateway integration tests.
pub struct MockGatewayServer {
    server: MockServer,
}

impl MockGatewayServer {
    /// Starts a new mock server.
    pub async fn start() -> Self {
        Self {
            server: MockServer::start().await,
        }
    }

    /// Base URI of the mock server.
    #[must_use]
    pub fn uri(&self) -> String {
        self.server.uri()
    }

    /// Mounts a streaming chat completion response and asserts exact headers.
    pub async fn mount_chat_stream(&self, expected_headers: &[(&str, &str)], body: &str) {
        let mut mock = Mock::given(method("POST")).and(path("/chat/completions"));
        for (name, value) in expected_headers {
            mock = mock.and(header(*name, *value));
        }
        mock.respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Type", "text/event-stream")
                .set_body_string(body),
        )
        .expect(1)
        .mount(&self.server)
        .await;
    }

    /// Mounts a JSON response for a POST endpoint.
    pub async fn mount_json(&self, endpoint: &str, status: u16, body: Value) {
        Mock::given(method("POST"))
            .and(path(endpoint))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .expect(1)
            .mount(&self.server)
            .await;
    }

    /// Mounts a sequence of failures followed by one success.
    pub async fn mount_retry_sequence(&self, status: u16, failures: u64, success: Value) {
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(status))
            .up_to_n_times(failures)
            .expect(failures)
            .mount(&self.server)
            .await;

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(success))
            .expect(1)
            .mount(&self.server)
            .await;
    }

    /// Mounts a fixed number of failures for one endpoint.
    pub async fn mount_failures(&self, endpoint: &str, status: u16, times: u64) {
        Mock::given(method("POST"))
            .and(path(endpoint))
            .respond_with(ResponseTemplate::new(status))
            .up_to_n_times(times)
            .expect(times)
            .mount(&self.server)
            .await;
    }

    /// All requests received by the server.
    pub async fn received_requests(&self) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .expect("received requests")
    }

    /// Verifies all mounted expectations.
    pub async fn verify(&self) {
        self.server.verify().await;
    }
}
