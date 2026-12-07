//! Built-in tool handlers, dispatched by tool name.

pub mod activity;
pub mod admin;
pub mod ai;
pub mod ai_custom;
pub mod analytics;
pub mod args;
pub mod core;
pub mod explorer;
pub mod groups;
pub mod moderation;
pub mod pm;
pub mod projections;
pub mod tag_groups;
pub mod themes;
pub mod webhooks;
pub mod workflows;
pub mod writes;

use args::Args;
use serde_json::Value;

use crate::ctx::Ctx;
use crate::resp::{Out, text_error};

/// Run a built-in tool. Returns `None` when no handler exists for `name`.
pub async fn dispatch(ctx: &Ctx, name: &str, a: &Args) -> Option<Out> {
    let r = match name {
        "discourse_select_site" => core::select_site(ctx, a).await,
        "discourse_search" => core::search(ctx, a).await,
        "discourse_filter_topics" => core::filter_topics(ctx, a).await,
        "discourse_read_topic" => core::read_topic(ctx, a).await,
        "discourse_read_post" => core::read_post(ctx, a).await,
        "discourse_read_topic_posts" => core::read_topic_posts(ctx, a).await,
        "discourse_search_posts" => core::search_posts(ctx, a).await,
        "discourse_get_user" => core::get_user(ctx, a).await,
        "discourse_list_user_posts" => core::list_user_posts(ctx, a).await,
        "discourse_list_users" => core::list_users(ctx, a).await,
        "discourse_list_user_actions" => core::list_user_actions(ctx, a).await,
        "discourse_get_chat_messages" => core::get_chat_messages(ctx, a).await,
        "discourse_get_draft" => writes::get_draft(ctx, a).await,
        "discourse_save_draft" => writes::save_draft(ctx, a).await,
        "discourse_delete_draft" => writes::delete_draft(ctx, a).await,
        "discourse_create_post" => writes::create_post(ctx, a).await,
        "discourse_create_topic" => writes::create_topic(ctx, a).await,
        "discourse_create_category" => writes::create_category(ctx, a).await,
        "discourse_create_user" => writes::create_user(ctx, a).await,
        "discourse_update_post" => writes::update_post(ctx, a).await,
        "discourse_update_topic" => writes::update_topic(ctx, a).await,
        "discourse_update_user" => writes::update_user(ctx, a).await,
        "discourse_upload_file" => writes::upload_file(ctx, a).await,
        "discourse_get_query" => explorer::get_query(ctx, a).await,
        "discourse_run_query" => explorer::run_query(ctx, a).await,
        "discourse_create_query" => explorer::create_query(ctx, a).await,
        "discourse_update_query" => explorer::update_query(ctx, a).await,
        "discourse_delete_query" => explorer::delete_query(ctx, a).await,
        "discourse_list_private_messages" => pm::list(ctx, a).await,
        "discourse_read_private_message" => pm::read(ctx, a).await,
        "discourse_create_private_message" => pm::create(ctx, a).await,
        "discourse_reply_private_message" => pm::reply(ctx, a).await,
        "discourse_invite_to_private_message" => pm::invite(ctx, a).await,
        "discourse_get_post_replies" => activity::get_post_replies(ctx, a).await,
        "discourse_list_latest_posts" => activity::list_latest_posts(ctx, a).await,
        "discourse_get_topic_view_stats" => activity::get_topic_view_stats(ctx, a).await,
        "discourse_get_user_summary" => activity::get_user_summary(ctx, a).await,
        "discourse_list_directory_items" => activity::list_directory_items(ctx, a).await,
        "discourse_list_categories" => admin::list_categories(ctx, a).await,
        "discourse_list_site_settings" => admin::list_site_settings(ctx, a).await,
        "discourse_manage_user_activation" => admin::manage_user_activation(ctx, a).await,
        "discourse_update_site_setting" => admin::update_site_setting(ctx, a).await,
        "discourse_list_webhooks" => webhooks::list_webhooks(ctx, a).await,
        "discourse_get_webhook" => webhooks::get_webhook(ctx, a).await,
        "discourse_create_webhook" => webhooks::create_webhook(ctx, a).await,
        "discourse_update_webhook" => webhooks::update_webhook(ctx, a).await,
        "discourse_delete_webhook" => webhooks::delete_webhook(ctx, a).await,
        "discourse_list_webhook_events" => webhooks::list_webhook_events(ctx, a).await,
        "discourse_ping_webhook" => webhooks::ping_webhook(ctx, a).await,
        "discourse_redeliver_webhook_event" => webhooks::redeliver_webhook_event(ctx, a).await,
        "discourse_list_groups" => groups::list_groups(ctx, a).await,
        "discourse_get_group" => groups::get_group(ctx, a).await,
        "discourse_create_group" => groups::create_group(ctx, a).await,
        "discourse_update_group" => groups::update_group(ctx, a).await,
        "discourse_delete_group" => groups::delete_group(ctx, a).await,
        "discourse_list_group_members" => groups::list_group_members(ctx, a).await,
        "discourse_list_group_membership_requests" => {
            groups::list_group_membership_requests(ctx, a).await
        }
        "discourse_invite_group_members_by_email" => {
            groups::invite_group_members_by_email(ctx, a).await
        }
        "discourse_handle_group_membership_request" => {
            groups::handle_group_membership_request(ctx, a).await
        }
        "discourse_request_group_membership" => groups::request_group_membership(ctx, a).await,
        "discourse_join_group" => groups::join_or_leave_group(ctx, a, true).await,
        "discourse_leave_group" => groups::join_or_leave_group(ctx, a, false).await,
        "discourse_list_group_posts" => groups::list_group_posts(ctx, a).await,
        n if n.starts_with("discourse_add_group_") || n.starts_with("discourse_remove_group_") => {
            groups::member_mutation(ctx, a, n).await
        }
        "discourse_search_tag_groups" => tag_groups::search_tag_groups(ctx, a).await,
        "discourse_list_tag_groups" => tag_groups::list_tag_groups(ctx, a).await,
        "discourse_get_tag_group" => tag_groups::get_tag_group_tool(ctx, a).await,
        "discourse_create_tag_group" => tag_groups::create_tag_group(ctx, a).await,
        "discourse_update_tag_group" => tag_groups::update_tag_group(ctx, a).await,
        "discourse_delete_tag_group" => tag_groups::delete_tag_group(ctx, a).await,
        "discourse_get_review_queue_count" => moderation::get_review_queue_count(ctx, a).await,
        "discourse_list_reviewables" => moderation::list_reviewables(ctx, a).await,
        "discourse_list_reviewable_topics" => moderation::list_reviewable_topics(ctx, a).await,
        "discourse_get_reviewable" => moderation::get_reviewable(ctx, a).await,
        "discourse_get_user_moderation_summary" => {
            moderation::get_user_moderation_summary(ctx, a).await
        }
        "discourse_get_post_revision" => moderation::get_post_revision(ctx, a).await,
        "discourse_perform_reviewable_action" => {
            moderation::perform_reviewable_action(ctx, a).await
        }
        "discourse_list_workflows" => workflows::list_workflows(ctx, a).await,
        "discourse_get_workflow" => workflows::get_workflow(ctx, a).await,
        "discourse_list_workflow_node_types" => workflows::list_node_types(ctx, a).await,
        "discourse_resolve_workflow_entity" => workflows::resolve_entity(ctx, a).await,
        "discourse_list_workflow_templates" => workflows::list_templates(ctx, a).await,
        "discourse_list_workflow_executions" => workflows::list_executions(ctx, a).await,
        "discourse_get_workflow_execution" => workflows::get_execution(ctx, a).await,
        "discourse_list_workflow_versions" => workflows::list_versions(ctx, a).await,
        "discourse_list_workflow_credentials" => workflows::list_credentials(ctx, a).await,
        "discourse_evaluate_workflow_expression" => workflows::evaluate_expression(ctx, a).await,
        "discourse_create_workflow" => workflows::create_workflow(ctx, a).await,
        "discourse_update_workflow" => workflows::update_workflow(ctx, a).await,
        "discourse_delete_workflow" => workflows::delete_workflow(ctx, a).await,
        "discourse_discard_workflow_draft" => workflows::discard_draft(ctx, a).await,
        "discourse_restore_workflow_version" => workflows::restore_version(ctx, a).await,
        "discourse_run_workflow" => workflows::run_workflow(ctx, a).await,
        "discourse_run_workflow_step" => workflows::run_workflow_step(ctx, a).await,
        "discourse_update_workflow_pin_data" => workflows::update_pin_data(ctx, a).await,
        "discourse_list_themes" => themes::list_themes(ctx, a).await,
        "discourse_get_theme" => themes::get_theme(ctx, a).await,
        "discourse_create_theme" => themes::create_theme(ctx, a).await,
        "discourse_install_theme" => themes::install_theme(ctx, a).await,
        "discourse_update_theme" => themes::update_theme(ctx, a).await,
        "discourse_update_theme_fields" => themes::update_theme_fields(ctx, a).await,
        "discourse_update_theme_setting" => themes::update_theme_setting(ctx, a).await,
        "discourse_update_theme_translations" => themes::update_theme_translations(ctx, a).await,
        "discourse_sync_remote_theme" => themes::sync_remote_theme(ctx, a).await,
        "discourse_upload_theme_asset" => themes::upload_theme_asset(ctx, a).await,
        "discourse_delete_theme" => themes::delete_theme(ctx, a).await,
        "discourse_list_reports" => analytics::list_reports(ctx, a).await,
        "discourse_get_report" => analytics::get_report(ctx, a).await,
        "discourse_get_support_dashboard" => analytics::get_support_dashboard(ctx, a).await,
        "discourse_ai_get_topic_summary" => analytics::ai_get_topic_summary(ctx, a).await,
        "discourse_ai_semantic_search" => analytics::ai_semantic_search(ctx, a).await,
        "discourse_ai_list_sentiment_posts" => analytics::ai_list_sentiment_posts(ctx, a).await,
        "discourse_ai_list_agents" => ai::list_agents(ctx, a).await,
        "discourse_ai_get_agent" => ai::get_agent(ctx, a).await,
        "discourse_ai_create_agent" => ai::create_agent(ctx, a).await,
        "discourse_ai_update_agent" => ai::update_agent(ctx, a).await,
        "discourse_ai_delete_agent" => ai::delete_agent(ctx, a).await,
        "discourse_ai_create_agent_user" => ai::create_agent_user(ctx, a).await,
        "discourse_ai_export_agent" => ai::export_agent(ctx, a).await,
        "discourse_ai_import_agent" => ai::import_agent(ctx, a).await,
        "discourse_ai_list_features" => ai::list_features(ctx, a).await,
        "discourse_ai_get_feature_config" => ai::get_feature_config(ctx, a).await,
        "discourse_ai_update_feature_config" => ai::update_feature_config(ctx, a).await,
        "discourse_ai_get_custom_tool_guide" => ai_custom::get_guide(ctx, a).await,
        "discourse_ai_list_custom_tools" => ai_custom::list_custom_tools(ctx, a).await,
        "discourse_ai_get_custom_tool" => ai_custom::get_custom_tool(ctx, a).await,
        "discourse_ai_create_custom_tool" => ai_custom::create_custom_tool(ctx, a).await,
        "discourse_ai_update_custom_tool" => ai_custom::update_custom_tool(ctx, a).await,
        "discourse_ai_delete_custom_tool" => ai_custom::delete_custom_tool(ctx, a).await,
        "discourse_ai_test_custom_tool" => ai_custom::test_custom_tool(ctx, a).await,
        "discourse_ai_export_custom_tool" => ai_custom::export_custom_tool(ctx, a).await,
        "discourse_ai_import_custom_tool" => ai_custom::import_custom_tool(ctx, a).await,
        _ => return None,
    };
    Some(r.unwrap_or_else(|e| text_error(e.to_string())))
}

/// zod `preprocess` steps that run before schema validation.
pub fn preprocess(name: &str, args: &mut serde_json::Value) -> Vec<String> {
    let mut blanked = Vec::new();
    let Some(m) = args.as_object_mut() else {
        return blanked;
    };
    // groups/common.ts optionalString(): blank strings become undefined.
    let blank_to_undefined: &[&str] = match name {
        "discourse_list_groups" => &["filter", "username"],
        "discourse_get_group" => &["name"],
        "discourse_list_group_members" | "discourse_list_group_membership_requests" => &["filter"],
        _ => &[],
    };
    // z.string().trim() transforms.
    let trimmed: &[&str] = match name {
        "discourse_list_categories" => &["term"],
        "discourse_create_theme" | "discourse_update_theme" => &["name"],
        "discourse_list_groups" => &["filter", "username"],
        "discourse_get_group" | "discourse_create_group" | "discourse_update_group" => &["name"],
        "discourse_list_group_members" | "discourse_list_group_membership_requests" => {
            &["name", "filter"]
        }
        "discourse_request_group_membership" => &["name", "reason"],
        "discourse_search_tag_groups" => &["q"],
        "discourse_perform_reviewable_action" => &["action_id"],
        "discourse_create_tag_group" | "discourse_update_tag_group" => &["name"],
        _ => &[],
    };
    if matches!(
        name,
        "discourse_create_tag_group" | "discourse_update_tag_group"
    ) {
        // optionalParentTagSchema: blank placeholder strings are treated as omitted.
        if m.get("parent_tag")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.trim().is_empty())
        {
            m.shift_remove("parent_tag");
        }
        let trim_name = |v: &mut serde_json::Value| {
            if let Some(serde_json::Value::String(s)) = v.get_mut("name") {
                *s = s.trim().to_string();
            }
        };
        if let Some(serde_json::Value::Array(items)) = m.get_mut("tags") {
            items.iter_mut().for_each(trim_name);
        }
        if let Some(p) = m.get_mut("parent_tag") {
            trim_name(p);
        }
    }
    // z.array(z.string().trim()...) element transforms.
    let trimmed_items: &[&str] = match name {
        "discourse_create_group" => &["owner_usernames", "usernames"],
        "discourse_search_tag_groups" => &["names"],
        "discourse_invite_group_members_by_email" => &["emails"],
        n if n.starts_with("discourse_add_group_") || n.starts_with("discourse_remove_group_") => {
            &["usernames", "user_emails"]
        }
        _ => &[],
    };
    for k in trimmed_items {
        if let Some(serde_json::Value::Array(items)) = m.get_mut(*k) {
            for it in items.iter_mut() {
                if let serde_json::Value::String(s) = it {
                    *s = s.trim().to_string();
                }
            }
        }
    }
    for k in trimmed {
        if let Some(serde_json::Value::String(s)) = m.get_mut(*k) {
            *s = s.trim().to_string();
        }
    }
    for k in blank_to_undefined {
        if m.get(*k)
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.trim().is_empty())
        {
            m.shift_remove(*k);
            blanked.push(k.to_string());
        }
    }
    blanked
}

/// zod `refine` checks that run after schema validation, as (path, message).
pub fn refine(name: &str, a: &Args) -> Vec<(String, String)> {
    let mut issues = Vec::new();
    let unique_ids: &[&str] = match name {
        "discourse_create_webhook" | "discourse_update_webhook" => {
            &["event_type_ids", "category_ids", "tag_ids", "group_ids"]
        }
        _ => &[],
    };
    for k in unique_ids {
        if let Some(items) = a.array(k) {
            let mut seen = std::collections::HashSet::new();
            if !items.iter().all(|v| seen.insert(v.to_string())) {
                issues.push((k.to_string(), "IDs must be unique".to_string()));
            }
        }
    }
    if matches!(
        name,
        "discourse_get_theme"
            | "discourse_update_theme"
            | "discourse_update_theme_fields"
            | "discourse_update_theme_setting"
            | "discourse_update_theme_translations"
    ) && a.i64("theme_id") == Some(0)
    {
        issues.push(("theme_id".into(), "ID must be nonzero".into()));
    }
    if name == "discourse_update_workflow" {
        issues.extend(workflows::refine_operations(a));
    }
    if name == "discourse_search_tag_groups" {
        if let Some(names) = a.array("names") {
            let mut seen = std::collections::HashSet::new();
            for (i, n) in names.iter().enumerate() {
                if !seen.insert(n.as_str().unwrap_or_default().to_lowercase()) {
                    issues.push((
                        format!("names[{i}]"),
                        "names must be unique case-insensitively".into(),
                    ));
                }
            }
        }
    }
    if matches!(
        name,
        "discourse_create_tag_group" | "discourse_update_tag_group"
    ) {
        if let Some(perms) = a.array("permissions") {
            let mut seen = std::collections::HashSet::new();
            for (i, p) in perms.iter().enumerate() {
                let g = p.get("group_id").map(|v| v.to_string()).unwrap_or_default();
                if !seen.insert(g.clone()) {
                    issues.push((
                        format!("permissions[{i}].group_id"),
                        format!("group_id {g} appears more than once"),
                    ));
                }
            }
        }
    }
    if name.starts_with("discourse_ai_") && name.contains("_agent") {
        if a.get("id").and_then(Value::as_f64) == Some(0.0) {
            issues.push(("id".into(), "Agent ID must be nonzero".into()));
        }
        if let Some(ids) = a.array("subagent_ids") {
            for (i, v) in ids.iter().enumerate() {
                if v.as_f64() == Some(0.0) {
                    issues.push((
                        format!("subagent_ids[{i}]"),
                        "Agent ID must be nonzero".into(),
                    ));
                }
            }
            let uniq: std::collections::HashSet<String> =
                ids.iter().map(crate::js::js_string).collect();
            if uniq.len() > 20 {
                issues.push((
                    "subagent_ids".into(),
                    "At most 20 unique subagent IDs are allowed".into(),
                ));
            }
        }
    }
    if matches!(
        name,
        "discourse_ai_create_custom_tool"
            | "discourse_ai_update_custom_tool"
            | "discourse_ai_import_custom_tool"
    ) {
        let (params, prefix) = if name == "discourse_ai_import_custom_tool" {
            (
                a.get("ai_tool").and_then(|t| t.get("parameters")),
                "ai_tool.parameters",
            )
        } else {
            (a.get("parameters"), "parameters")
        };
        for (i, p) in params
            .and_then(Value::as_array)
            .map(|v| v.as_slice())
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if let Some(items) = p.get("enum").and_then(Value::as_array) {
                let uniq: std::collections::HashSet<String> =
                    items.iter().map(crate::js::js_string).collect();
                if uniq.len() != items.len() {
                    issues.push((
                        format!("{prefix}[{i}].enum"),
                        "enum values must be unique".into(),
                    ));
                }
            }
        }
    }
    if name == "discourse_ai_import_agent" {
        let ok = |k: &str| {
            a.get("bundle")
                .and_then(|b| b.get(k))
                .is_some_and(Value::is_object)
        };
        if !ok("agent") && !ok("persona") {
            issues.push((
                "bundle".into(),
                "Agent import bundle must contain an agent or persona object".into(),
            ));
        }
    }
    if name == "discourse_ai_update_feature_config"
        && a.get("settings")
            .and_then(Value::as_object)
            .is_some_and(|m| m.is_empty())
    {
        issues.push(("settings".into(), "Provide at least one setting".into()));
    }
    if name == "discourse_update_theme_translations" {
        let n = a
            .get("translations")
            .and_then(|v| v.as_object())
            .map(|m| m.len())
            .unwrap_or(0);
        if n == 0 || n > 200 {
            issues.push((
                "translations".into(),
                "translations must contain 1-200 entries".into(),
            ));
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_catalog_tool_has_a_dispatch_arm() {
        let src = include_str!("mod.rs");
        let dispatch = &src[src.find("pub async fn dispatch").expect("dispatch fn")..];
        let dispatch = &dispatch[..dispatch.find("_ => return None").expect("fallback arm")];
        let missing: Vec<&str> = crate::catalog::CATALOG
            .iter()
            .map(|e| e.name())
            .filter(|n| n.starts_with("discourse_"))
            .filter(|n| {
                let by_prefix = n.starts_with("discourse_add_group_")
                    || n.starts_with("discourse_remove_group_");
                !by_prefix && !dispatch.contains(&format!("\"{n}\" =>"))
            })
            .collect();
        assert!(missing.is_empty(), "tools without handlers: {missing:?}");
        assert_eq!(crate::catalog::CATALOG.len(), 143);
    }
}
