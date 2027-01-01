//! Keep credentials, queries and responses out of argv, errors and usage events.
use super::*;
use std::process::Command;

pub struct Client(String);
const VIEWER: &str = r#"query Viewer($after:String) {
 viewer { id organization { id name } teams(first:100,after:$after) { nodes {id name} pageInfo {hasNextPage endCursor} } }
}"#;
const PROJECTS: &str = r#"query Projects($after:String) {
 projects(first:100,after:$after) { nodes {id name} pageInfo {hasNextPage endCursor} }
}"#;
const TEAMS: &str = r#"query Teams($id:String!, $after:String) {
 project(id:$id) { teams(first:100,after:$after) { nodes {id name} pageInfo {hasNextPage endCursor} } }
}"#;
const LIST: &str = r#"query Issues($filter:IssueFilter!, $after:String, $archive:Boolean!, $preview:Boolean!) {
 viewer {organization {id}}
 issues(first:50,after:$after,filter:$filter,includeArchived:$archive,orderBy:updatedAt) {
 nodes { ...Summary description @include(if:$preview) priorityLabel @include(if:$preview)
 cycle @include(if:$preview) { number } } pageInfo {hasNextPage endCursor}
 }
}"#;
const CREATE: &str = r#"mutation Create($input:IssueCreateInput!) {
 issueCreate(input:$input) { success issue { ...Summary } }
}"#;
const SUMMARY: &str = r#"fragment Summary on Issue {
 id identifier number title url state {name type} assignee {name} team {name} project {name}
}"#;

#[derive(Deserialize)]
pub struct Page<T> {
    pub nodes: Vec<T>,
    #[serde(rename = "pageInfo")]
    info: PageInfo,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}
impl<T> Page<T> {
    pub fn next(&self) -> App<Option<String>> {
        if self.info.has_next_page {
            Ok(Some(
                self.info
                    .end_cursor
                    .clone()
                    .filter(|s| !s.is_empty())
                    .ok_or("Missing Linear cursor")?,
            ))
        } else {
            Ok(None)
        }
    }
}

pub struct Account {
    pub org: Name,
    pub user: String,
    pub teams: Vec<Name>,
}
impl Client {
    pub fn connect() -> App<Self> {
        let mut cmd = if cfg!(target_os = "macos") {
            let mut c = Command::new("security");
            c.args(["find-generic-password", "-s", "rex-linear", "-w"]);
            c
        } else {
            let mut c = Command::new("secret-tool");
            c.args(["lookup", "service", "rex-linear"]);
            c
        };
        let response =
            capture(&mut cmd, None, 15).map_err(|_| "Cannot read rex-linear from keyring")?;
        let key = response.out.trim();
        if !response.status.success()
            || key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(
                "Store a Linear API key in the rex-linear keyring entry · see cheat rex".into(),
            );
        }
        Ok(Self(key.to_owned()))
    }
    fn query(&self, query: &str, vars: V) -> App<V> {
        let body = json!({"query":query,"variables":vars}).to_string();
        // curl's config reader accepts JSON string escaping for quotes and backslashes.
        let config = format!(
            "header = \"Authorization: {}\"\ndata-binary = {}\n",
            self.0,
            json!(body)
        );
        let result = capture(
            Command::new("curl").args([
                "-q",
                "-fsS",
                "--max-time",
                "12",
                "--header",
                "Content-Type: application/json",
                "--config",
                "-",
                "https://api.linear.app/graphql",
            ]),
            Some(&config),
            15,
        )?;
        if !result.status.success() {
            return Err("Linear unavailable · check connection, API key and permissions".into());
        }
        let mut data: V = serde_json::from_str(&result.out)?;
        if yes(&data["errors"]) || !data["data"].is_object() {
            return Err("Linear rejected request · check access and scope".into());
        }
        Ok(data["data"].take())
    }
    fn names(&self, query: &str, mut vars: V, path: &str) -> App<(V, Vec<Name>)> {
        let mut names = Vec::new();
        loop {
            let data = self.query(query, vars.clone())?;
            let page: Page<Name> =
                serde_json::from_value(data.pointer(path).ok_or("Missing Linear scope")?.clone())?;
            let next = page.next()?;
            names.extend(page.nodes);
            let Some(cursor) = next else {
                return Ok((data, names));
            };
            vars["after"] = json!(cursor);
        }
    }
    pub fn account(&self, scope: &Scope) -> App<Account> {
        let (data, teams) = self.names(VIEWER, json!({}), "/viewer/teams")?;
        let viewer = &data["viewer"];
        let org: Name = serde_json::from_value(viewer["organization"].clone())?;
        scope.verify(&org.id)?;
        Ok(Account {
            org,
            user: field(viewer, "id")?.into(),
            teams,
        })
    }
    pub fn projects(&self) -> App<Vec<Name>> {
        Ok(self.names(PROJECTS, json!({}), "/projects")?.1)
    }
    pub fn teams(&self, project: &Name) -> App<Vec<Name>> {
        Ok(self
            .names(TEAMS, json!({"id":project.id}), "/project/teams")?
            .1)
    }
    pub fn issues(
        &self,
        org: &str,
        filter: V,
        after: Option<String>,
        archive: bool,
    ) -> App<Page<Issue>> {
        let mut data = self.query(
            &format!("{LIST} {SUMMARY}"),
            json!({"filter":filter,"after":after,"archive":archive,"preview":!archive}),
        )?;
        if field(&data["viewer"]["organization"], "id")? != org {
            return Err("Linear workspace changed".into());
        }
        Ok(serde_json::from_value(data["issues"].take())?)
    }
    pub fn create(&self, input: V) -> App<Issue> {
        let mut data = self.query(&format!("{CREATE} {SUMMARY}"), json!({"input":input}))?;
        if data["issueCreate"]["success"] != true {
            return Err("Issue creation not confirmed".into());
        }
        Ok(serde_json::from_value(data["issueCreate"]["issue"].take())?)
    }
}
