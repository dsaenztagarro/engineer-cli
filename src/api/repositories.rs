//! The repositories engineer holds (`/api/v1/repositories`), read for the remote each one names.

use serde::Deserialize;

use super::{ApiClient, ApiError};

const PER_PAGE: u32 = 200;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Repository {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub repo_url: Option<String>,
}

#[derive(Deserialize)]
struct RepositoryPage {
    data: Vec<Repository>,
    #[serde(default)]
    total: u64,
}

impl ApiClient {
    /// Every page of them.
    pub async fn list_repositories(&self) -> Result<Vec<Repository>, ApiError> {
        let mut all = Vec::new();
        for page in 1.. {
            let read: RepositoryPage = self
                .get(
                    "/api/v1/repositories",
                    &[
                        ("page", page.to_string()),
                        ("per_page", PER_PAGE.to_string()),
                    ],
                )
                .await?;
            let fetched = read.data.len();
            all.extend(read.data);
            if fetched == 0 || all.len() as u64 >= read.total {
                break;
            }
        }
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn every_page_of_repositories_is_read() {
        let server = MockServer::start().await;
        let repo =
            |id: i64| serde_json::json!({ "id": id, "name": format!("r{id}"), "repo_url": null });
        Mock::given(method("GET"))
            .and(path("/api/v1/repositories"))
            .and(query_param("page", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [repo(1)], "page": 1, "per_page": 1, "total": 2
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/repositories"))
            .and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [repo(2)], "page": 2, "per_page": 1, "total": 2
            })))
            .expect(1)
            .mount(&server)
            .await;

        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "t".into());
        let ids: Vec<i64> = api
            .list_repositories()
            .await
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, vec![1, 2]);
    }
}
