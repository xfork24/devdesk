//! What a reading of remote CI says about the merge candidate of a delivery.
use crate::runtime_support::*;

/// GitHub tests the pushed head. Once the target has moved on, the candidate is a merge of both
/// with other content, so a success of the head is no evidence for it.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct RemoteCiCandidate {
    pub candidate: String,
    pub candidate_tree: String,
    /// The tree of the commit GitHub tested.
    pub commit_tree: String,
}

impl RemoteCiCandidate {
    fn covered(&self) -> bool {
        self.commit_tree == self.candidate_tree
    }

    pub(crate) fn receipt(&self, commit: &str, reading: Value) -> Value {
        let mut receipt = reading;
        receipt["candidate_revision"] = json!(self.candidate);
        receipt["candidate_tree"] = json!(self.candidate_tree);
        receipt["commit_tree"] = json!(self.commit_tree);
        receipt["covers_candidate"] = json!(self.covered());
        if !self.covered() {
            if receipt["conclusion"] == "success" {
                receipt["conclusion"] = json!("inconclusive");
            }
            receipt["summary"] = json!(format!(
                "{}。这些结论属于 PR 头提交 {commit}，它与合入候选 {} 的内容不同（目标分支已前移），不能证明候选通过",
                receipt["summary"].as_str().unwrap_or_default(),
                self.candidate
            ));
        }
        receipt
    }

    /// Checked against the frozen trees, not against what the receipt says of itself.
    pub(crate) fn accepts(&self, receipt: &Value) -> bool {
        receipt["candidate_revision"] == self.candidate
            && receipt["candidate_tree"] == self.candidate_tree
            && receipt["commit_tree"] == self.commit_tree
            && receipt["covers_candidate"] == self.covered()
            && (self.covered() || receipt["conclusion"] != "success")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_is_refused_for_a_candidate_with_other_content() {
        let moved = RemoteCiCandidate {
            candidate: "c".into(),
            candidate_tree: "merged".into(),
            commit_tree: "head".into(),
        };
        let mut receipt = moved.receipt("h", json!({"conclusion":"success","summary":"1"}));
        assert_eq!(receipt["conclusion"], "inconclusive");
        assert!(moved.accepts(&receipt));
        receipt["conclusion"] = json!("success");
        assert!(!moved.accepts(&receipt));
        receipt["covers_candidate"] = json!(true);
        assert!(!moved.accepts(&receipt));
    }
}
