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
