use std::ffi::OsString;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Thin wrapper over the `glab` binary (overridable with `GSMR_GLAB`).
pub struct Glab {
    bin: OsString,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pipeline {
    pub status: String,
}

/// The subset of the GitLab merge request JSON that gsmr uses.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mr {
    pub iid: u32,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    /// Older GitLab versions only report `work_in_progress`.
    #[serde(default, skip_serializing)]
    work_in_progress: bool,
    #[serde(default)]
    pub source_branch: String,
    #[serde(default)]
    pub target_branch: String,
    #[serde(default)]
    pub detailed_merge_status: Option<String>,
    #[serde(default)]
    pub head_pipeline: Option<Pipeline>,
    /// Older GitLab versions only report `pipeline`; kept separate because
    /// newer ones send both and an alias would be a duplicate field.
    #[serde(default, skip_serializing)]
    pipeline: Option<Pipeline>,
    #[serde(default)]
    pub web_url: Option<String>,
    /// Head commit of the source branch; after a merge, the commit that was merged.
    #[serde(default)]
    pub sha: Option<String>,
}

impl Mr {
    fn normalized(mut self) -> Mr {
        self.draft |= self.work_in_progress;
        if self.head_pipeline.is_none() {
            self.head_pipeline = self.pipeline.take();
        }
        self
    }
}

#[derive(Deserialize)]
struct GqlPipeline {
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlMr {
    iid: String,
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    source_branch: String,
    #[serde(default)]
    target_branch: String,
    detailed_merge_status: Option<String>,
    head_pipeline: Option<GqlPipeline>,
    web_url: Option<String>,
}

impl GqlMr {
    /// GraphQL enums are upper case; the REST API (and the rest of gsmr) uses lower case.
    fn into_mr(self) -> Option<Mr> {
        Some(Mr {
            iid: self.iid.parse().ok()?,
            state: self.state.to_lowercase(),
            draft: self.draft,
            work_in_progress: false,
            source_branch: self.source_branch,
            target_branch: self.target_branch,
            detailed_merge_status: self.detailed_merge_status.map(|s| s.to_lowercase()),
            head_pipeline: self.head_pipeline.map(|p| Pipeline {
                status: p.status.to_lowercase(),
            }),
            pipeline: None,
            web_url: self.web_url,
            sha: None,
        })
    }
}

#[derive(Deserialize)]
struct GqlNodes {
    nodes: Vec<GqlMr>,
}

#[derive(Deserialize)]
struct GqlProject {
    #[serde(rename = "byIid")]
    by_iid: GqlNodes,
    #[serde(rename = "byBranch")]
    by_branch: GqlNodes,
}

#[derive(Deserialize)]
struct GqlData {
    project: Option<GqlProject>,
}

#[derive(Deserialize)]
struct GqlReply {
    data: Option<GqlData>,
}

/// Merge requests fetched in one GraphQL request.
pub struct MrBatch {
    /// The requested IIDs.
    pub by_iid: Vec<Mr>,
    /// The open MRs of the requested source branches.
    pub by_branch: Vec<Mr>,
}

impl Glab {
    pub fn new() -> Glab {
        Glab {
            bin: std::env::var_os("GSMR_GLAB").unwrap_or_else(|| "glab".into()),
        }
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let out = Command::new(&self.bin)
            .args(args)
            // plain output, no prompts or update checks
            .env("NO_COLOR", "1")
            .env("NO_PROMPT", "1")
            .env("GLAB_CHECK_UPDATE", "false")
            .output()
            .map_err(|e| Error::GlabFailed(format!("cannot run glab: {e}")))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(Error::GlabFailed(format!(
                "glab {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }

    fn parse<T: for<'de> Deserialize<'de>>(args: &[&str], text: &str) -> Result<T> {
        serde_json::from_str(text).map_err(|e| {
            Error::GlabFailed(format!(
                "glab {} returned invalid JSON: {e}",
                args.join(" ")
            ))
        })
    }

    /// The open merge request whose source branch is `branch`, if any.
    pub fn mr_for_branch(&self, branch: &str) -> Result<Option<Mr>> {
        let args = ["mr", "list", "--source-branch", branch, "-F", "json"];
        let text = self.run(&args)?;
        if text.is_empty() {
            return Ok(None);
        }
        let mrs: Vec<Mr> = Self::parse(&args, &text)?;
        Ok(mrs
            .into_iter()
            .map(Mr::normalized)
            .find(|m| m.source_branch.is_empty() || m.source_branch == branch))
    }

    /// The merged merge request whose source branch is `branch`, if any.
    pub fn merged_mr_for_branch(&self, branch: &str) -> Result<Option<Mr>> {
        let args = [
            "mr",
            "list",
            "--source-branch",
            branch,
            "--merged",
            "-F",
            "json",
        ];
        let text = self.run(&args)?;
        if text.is_empty() {
            return Ok(None);
        }
        let mrs: Vec<Mr> = Self::parse(&args, &text)?;
        Ok(mrs.into_iter().map(Mr::normalized).find(|m| {
            m.state == "merged" && (m.source_branch.is_empty() || m.source_branch == branch)
        }))
    }

    pub fn mr_set_target(&self, iid: u32, target: &str) -> Result<()> {
        let id = iid.to_string();
        self.run(&["mr", "update", id.as_str(), "--target-branch", target])
            .map(|_| ())
    }

    /// MRs by IID and open MRs by source branch of `project` (`group/name`), in a
    /// single `glab api graphql` call.
    pub fn mrs_batch(&self, project: &str, iids: &[u32], branches: &[String]) -> Result<MrBatch> {
        let lit = |s: &str| serde_json::to_string(s).expect("string literal");
        let iids = iids
            .iter()
            .map(|i| lit(&i.to_string()))
            .collect::<Vec<_>>()
            .join(",");
        let branches = branches
            .iter()
            .map(|b| lit(b))
            .collect::<Vec<_>>()
            .join(",");
        let fields = "nodes { iid state draft sourceBranch targetBranch detailedMergeStatus \
                      webUrl headPipeline { status } }";
        let query = format!(
            "query {{ project(fullPath: {}) {{ \
             byIid: mergeRequests(iids: [{iids}], first: 100) {{ {fields} }} \
             byBranch: mergeRequests(sourceBranches: [{branches}], state: opened, first: 100) \
             {{ {fields} }} }} }}",
            lit(project)
        );
        let query_arg = format!("query={query}");
        let args = ["api", "graphql", "-f", query_arg.as_str()];
        let text = self.run(&args)?;
        let reply: GqlReply = Self::parse(&args, &text)?;
        let project = reply
            .data
            .and_then(|d| d.project)
            .ok_or_else(|| Error::GlabFailed(format!("project {project} not found")))?;
        let conv =
            |n: GqlNodes| -> Vec<Mr> { n.nodes.into_iter().filter_map(GqlMr::into_mr).collect() };
        Ok(MrBatch {
            by_iid: conv(project.by_iid),
            by_branch: conv(project.by_branch),
        })
    }

    pub fn mr_view(&self, iid: u32) -> Result<Mr> {
        let id = iid.to_string();
        let args = ["mr", "view", id.as_str(), "-F", "json"];
        let text = self.run(&args)?;
        Self::parse(&args, &text).map(Mr::normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_mr_view_with_duplicate_style_fields() {
        let text = r#"{"iid":1,"state":"opened","draft":true,"work_in_progress":true,
            "pipeline":{"status":"running"},"head_pipeline":{"status":"running"}}"#;
        let mr = Glab::parse::<Mr>(&[], text).unwrap().normalized();
        assert!(mr.draft);
        assert_eq!(mr.head_pipeline.unwrap().status, "running");
    }

    #[test]
    fn old_gitlab_fields_still_work() {
        let text = r#"{"iid":1,"work_in_progress":true,"pipeline":{"status":"success"}}"#;
        let mr = Glab::parse::<Mr>(&[], text).unwrap().normalized();
        assert!(mr.draft);
        assert_eq!(mr.head_pipeline.unwrap().status, "success");
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn minimal_mr_gets_defaults() {
        let mr = Glab::parse::<Mr>(&[], r#"{"iid":5}"#).unwrap().normalized();
        assert_eq!(mr.iid, 5);
        assert_eq!(mr.state, "");
        assert!(!mr.draft);
        assert!(mr.head_pipeline.is_none() && mr.web_url.is_none());
        assert!(mr.detailed_merge_status.is_none());
        assert_eq!(mr.source_branch, "");
    }

    #[test]
    fn missing_iid_is_invalid() {
        let e = Glab::parse::<Mr>(&["mr", "view"], r#"{"state":"opened"}"#).unwrap_err();
        assert_eq!(e.code(), "glab_failed");
        assert!(e.to_string().contains("invalid JSON"), "{e}");
        assert!(e.to_string().contains("mr view"), "{e}");
    }

    #[test]
    fn garbage_is_glab_failed() {
        let e = Glab::parse::<Mr>(&[], "<html>").unwrap_err();
        assert_eq!(e.code(), "glab_failed");
    }

    #[test]
    fn head_pipeline_wins_over_pipeline() {
        let t = r#"{"iid":1,"head_pipeline":{"status":"failed"},"pipeline":{"status":"success"}}"#;
        let mr = Glab::parse::<Mr>(&[], t).unwrap().normalized();
        assert_eq!(mr.head_pipeline.unwrap().status, "failed");
    }

    #[test]
    fn full_fields_are_read() {
        let t = r#"{"iid":9,"state":"opened","draft":false,"source_branch":"a","target_branch":"main",
            "detailed_merge_status":"mergeable","web_url":"https://x/9","unknown_field":1}"#;
        let mr = Glab::parse::<Mr>(&[], t).unwrap().normalized();
        assert_eq!(mr.target_branch, "main");
        assert_eq!(mr.detailed_merge_status.as_deref(), Some("mergeable"));
        assert_eq!(mr.web_url.as_deref(), Some("https://x/9"));
    }

    #[test]
    fn serialization_hides_legacy_fields() {
        let t = r#"{"iid":1,"work_in_progress":true,"pipeline":{"status":"success"}}"#;
        let mr = Glab::parse::<Mr>(&[], t).unwrap().normalized();
        let v = serde_json::to_value(&mr).unwrap();
        assert!(v.get("work_in_progress").is_none() && v.get("pipeline").is_none());
        assert_eq!(v["draft"], true);
    }
}
