//! Deferred props: loaded with one partial reload per group after the page
//! is shown.

use crate::navigation::VisitOptions;
use crate::protocol::Page;

/// The deferred groups whose props aren't on the page yet, in server order.
pub fn pending_groups(page: &Page) -> Vec<(String, Vec<String>)> {
    page.metadata
        .deferred_props
        .iter()
        .filter(|(_, props)| props.iter().any(|prop| page.get(prop).is_none()))
        .map(|(group, props)| (group.clone(), props.clone()))
        .collect()
}

/// The visit that loads one deferred group: an async partial reload that
/// keeps validation errors and the initial flash data.
pub fn group_visit(props: Vec<String>) -> VisitOptions {
    VisitOptions {
        only: props,
        deferred_props: true,
        preserve_errors: true,
        preserve_state: true,
        is_async: true,
        ..VisitOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_groups_with_missing_props_are_pending() {
        let page: Page = serde_json::from_value(json!({
            "component": "Dashboard", "url": "/dashboard", "version": "1",
            "props": { "stats": 1 },
            "deferredProps": { "default": ["stats"], "slow": ["chart", "report"] },
        }))
        .unwrap();

        assert_eq!(
            pending_groups(&page),
            [(
                "slow".to_owned(),
                vec!["chart".to_owned(), "report".to_owned()]
            )]
        );
    }
}
