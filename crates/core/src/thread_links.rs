//! Pull requests and issues linked to a thread. The client owns the link shape, so each list is
//! stored as the JSON array it sent and read back verbatim.

use kingscode_protocol::{DurableEvent, Thread, ThreadLinks};
use sqlx::sqlite::SqliteRow;

use crate::CoreError;
use crate::store::{CoreStore, db_err, now_epoch_ms, row_opt_str};

/// Most links one list may hold, so a runaway client cannot grow a thread row without bound.
const MAX_LINKS_PER_LIST: usize = 200;

fn parse_link_list(raw: Option<String>, column: &str) -> Result<Vec<serde_json::Value>, CoreError> {
    let Some(text) = raw else {
        return Ok(Vec::new());
    };
    match serde_json::from_str::<Vec<serde_json::Value>>(&text) {
        Ok(list) => Ok(list),
        Err(err) => Err(CoreError::Serialization(format!(
            "threads.{column} is not a JSON array: {err}"
        ))),
    }
}

/// Reads a thread row's link columns; `None` when nothing is linked.
pub(crate) fn row_to_thread_links(row: &SqliteRow) -> Result<Option<Box<ThreadLinks>>, CoreError> {
    let pull_requests = match row_opt_str(row, "pull_requests_json") {
        Ok(raw) => match parse_link_list(raw, "pull_requests_json") {
            Ok(list) => list,
            Err(err) => return Err(err),
        },
        Err(err) => return Err(err),
    };
    let issues = match row_opt_str(row, "issues_json") {
        Ok(raw) => match parse_link_list(raw, "issues_json") {
            Ok(list) => list,
            Err(err) => return Err(err),
        },
        Err(err) => return Err(err),
    };
    Ok(if pull_requests.is_empty() && issues.is_empty() {
        None
    } else {
        Some(Box::new(ThreadLinks {
            pull_requests,
            issues,
        }))
    })
}

fn encode_link_list(
    list: Option<&Vec<serde_json::Value>>,
    current: &[serde_json::Value],
) -> Result<Option<String>, CoreError> {
    let next = match list {
        Some(list) => list.as_slice(),
        None => current,
    };
    if next.len() > MAX_LINKS_PER_LIST {
        return Err(CoreError::InvalidInput(format!(
            "a thread can link at most {MAX_LINKS_PER_LIST} pull requests or issues"
        )));
    }
    if next.iter().any(|entry| !entry.is_object()) {
        return Err(CoreError::InvalidInput(
            "every linked pull request or issue must be an object".to_string(),
        ));
    }
    if next.is_empty() {
        return Ok(None);
    }
    match serde_json::to_string(next) {
        Ok(text) => Ok(Some(text)),
        Err(err) => Err(CoreError::Serialization(format!(
            "encode thread links: {err}"
        ))),
    }
}

impl CoreStore {
    /// Replaces `thread_id`'s linked pull requests and/or issues (an absent list is kept) and
    /// broadcasts the updated thread.
    ///
    /// # Errors
    /// `NotFound` for an unknown thread; `InvalidInput` for a list that is too long or holds a
    /// non-object entry.
    pub async fn set_thread_links(
        &self,
        thread_id: &str,
        pull_requests: Option<Vec<serde_json::Value>>,
        issues: Option<Vec<serde_json::Value>>,
    ) -> Result<Thread, CoreError> {
        let thread = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        let current = match thread.links.as_deref() {
            Some(links) => links.clone(),
            None => ThreadLinks::default(),
        };
        let pull_requests_json =
            match encode_link_list(pull_requests.as_ref(), &current.pull_requests) {
                Ok(json) => json,
                Err(err) => return Err(err),
            };
        let issues_json = match encode_link_list(issues.as_ref(), &current.issues) {
            Ok(json) => json,
            Err(err) => return Err(err),
        };
        if let Err(err) = sqlx::query(
            "UPDATE threads SET pull_requests_json = ?, issues_json = ?, updated_at_ms = ? \
             WHERE id = ?",
        )
        .bind(&pull_requests_json)
        .bind(&issues_json)
        .bind(now_epoch_ms())
        .bind(thread_id)
        .execute(self.db().writer())
        .await
        {
            return Err(db_err("set_thread_links", err));
        }
        let updated = match self.get_thread(thread_id).await {
            Ok(thread) => thread,
            Err(err) => return Err(err),
        };
        self.bus().publish_global(DurableEvent::ThreadUpdated {
            thread: updated.clone(),
        });
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_current_list_when_none_is_sent() {
        let current = vec![serde_json::json!({"number": 1})];
        match encode_link_list(None, &current) {
            Ok(Some(text)) => assert_eq!(text, r#"[{"number":1}]"#),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn stores_an_empty_list_as_null() {
        let current = vec![serde_json::json!({"number": 1})];
        assert!(matches!(
            encode_link_list(Some(&Vec::new()), &current),
            Ok(None)
        ));
    }

    #[test]
    fn refuses_non_objects_and_oversized_lists() {
        assert!(encode_link_list(Some(&vec![serde_json::json!(3)]), &[]).is_err());
        let many = vec![serde_json::json!({}); MAX_LINKS_PER_LIST + 1];
        assert!(encode_link_list(Some(&many), &[]).is_err());
    }

    #[test]
    fn parses_stored_lists() {
        match parse_link_list(Some(r#"[{"a":1}]"#.to_string()), "x") {
            Ok(list) => assert_eq!(list.len(), 1),
            Err(err) => panic!("{err}"),
        }
        assert!(parse_link_list(Some("{}".to_string()), "x").is_err());
        assert!(matches!(parse_link_list(None, "x"), Ok(list) if list.is_empty()));
    }
}
