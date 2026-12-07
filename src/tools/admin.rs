//! Administration and site-settings tools (administration/*, site_settings/*,
//! common/site_setting_values.ts).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::args::Args;
use crate::ctx::Ctx;
use crate::directories::{TraversalOptions, fetch_all_categories};
use crate::http::http_error;
use crate::js::*;
use crate::resp::*;

type R = anyhow::Result<Out>;

static CREDENTIAL_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|_)(?:secret|token|password|passphrase|private_key|access_keys?|api_keys?|credentials?)(?:$|_)").unwrap()
});
static SETTING_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9_]+$").unwrap());

fn setting_name(raw: &Value) -> String {
    coal_nn(&[get(raw, "setting"), get(raw, "name")])
        .map(|v| js_string(&v))
        .unwrap_or_default()
}

pub fn is_blocked_setting(def: &Value) -> bool {
    get(def, "secret") == Some(&Value::Bool(true)) || CREDENTIAL_NAME.is_match(&setting_name(def))
}

pub fn normalize_for_comparison(v: Option<&Value>) -> String {
    match v {
        Some(Value::Array(a)) => a.iter().map(js_string).collect::<Vec<_>>().join("|"),
        Some(Value::Bool(b)) => b.to_string(),
        None | Some(Value::Null) => String::new(),
        Some(other) => js_string(other),
    }
}

fn serialize_setting_value(v: &Value) -> Value {
    match v {
        Value::Array(a) => json!(a.iter().map(js_string).collect::<Vec<_>>().join("|")),
        other => other.clone(),
    }
}

/// JS `Number(string)` for the common decimal forms.
fn js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16)
            .map(|v| v as f64)
            .unwrap_or(f64::NAN);
    }
    match t {
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ if t.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c)) => {
            t.parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

fn fmt_num(v: &Value) -> String {
    js_string(v)
}

pub fn validate_setting_value(def: &Value, value: &Value) -> Option<String> {
    let name = setting_name(def);
    let ty = coal_nn(&[get(def, "type")])
        .map(|v| js_string(&v))
        .unwrap_or_else(|| "string".into())
        .to_lowercase();
    let scalar = if value.is_array() {
        None
    } else {
        Some(js_string(value).trim().to_string())
    };
    let mut numeric: Option<f64> = None;
    if (ty == "bool" || ty == "boolean")
        && !value.is_boolean()
        && scalar.as_deref() != Some("true")
        && scalar.as_deref() != Some("false")
    {
        return Some(format!("{name} must be a boolean"));
    }
    if ty == "int" || ty == "integer" {
        let int_re = Regex::new(r"^-?\d+$").unwrap();
        match value {
            Value::Number(n) if n.as_f64().is_some_and(|f| f.fract() == 0.0) => {
                numeric = n.as_f64()
            }
            Value::String(s) if int_re.is_match(s.trim()) => numeric = Some(js_number(s)),
            _ => return Some(format!("{name} must be an integer")),
        }
    }
    if ty == "float" {
        let n = match value {
            Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
            Value::String(s) if !s.trim().is_empty() => js_number(s),
            _ => f64::NAN,
        };
        if !n.is_finite() {
            return Some(format!("{name} must be a number"));
        }
        numeric = Some(n);
    }
    if let Some(n) = numeric {
        if let Some(min) = get(def, "min").filter(|v| v.is_number()) {
            if n < min.as_f64().unwrap_or(f64::NAN) {
                return Some(format!("{name} must be at least {}", fmt_num(min)));
            }
        }
        if let Some(max) = get(def, "max").filter(|v| v.is_number()) {
            if n > max.as_f64().unwrap_or(f64::NAN) {
                return Some(format!("{name} must be at most {}", fmt_num(max)));
            }
        }
    }
    if ty.contains("list") && !value.is_array() && !value.is_string() {
        return Some(format!("{name} must be an array or pipe-delimited string"));
    }
    if let Some(Value::Array(valid)) = get(def, "valid_values") {
        if !valid.is_empty() {
            let allowed: std::collections::HashSet<String> = valid
                .iter()
                .map(|i| {
                    js_string(&coal_or(
                        &[get(i, "value"), get(i, "id"), Some(i)],
                        Value::Null,
                    ))
                })
                .collect();
            let submitted: Vec<Value> = match value {
                Value::Array(a) => a.clone(),
                other => vec![other.clone()],
            };
            for item in submitted {
                let s = js_string(&item);
                if !allowed.contains(&s) {
                    return Some(format!(
                        "{name} contains unsupported value '{}'",
                        slice_chars(&s, 100)
                    ));
                }
            }
        }
    }
    None
}

fn is_setting_overridden(raw: &Value) -> bool {
    match get(raw, "overridden") {
        Some(Value::Bool(b)) => *b,
        _ => {
            js_string(&coal_or(&[get(raw, "value")], json!("")))
                != js_string(&coal_or(&[get(raw, "default")], json!("")))
        }
    }
}

fn requires_confirmation(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true))) || matches!(v, Some(Value::String(s)) if !s.is_empty())
}

fn bounded_scalar(v: Option<&Value>) -> Value {
    match v {
        Some(Value::String(s)) => json!(slice_chars(s, 1000)),
        Some(n @ (Value::Number(_) | Value::Bool(_) | Value::Null)) => n.clone(),
        Some(Value::Object(o)) => {
            let mut m = Map::new();
            for k in ["id", "name", "value", "label"] {
                if o.contains_key(k) {
                    m.insert(k.into(), bounded_scalar(o.get(k)));
                }
            }
            Value::Object(m)
        }
        Some(Value::Array(_)) => json!({}),
        None => json!(""),
    }
}

fn limited_array(v: Option<&Value>, limit: usize) -> Value {
    match v {
        Some(Value::Array(a)) => Value::Array(
            a.iter()
                .take(limit)
                .map(|x| bounded_scalar(Some(x)))
                .collect(),
        ),
        _ => Value::Null,
    }
}

fn limited_record(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Object(o)) => {
            let mut m = Map::new();
            for (k, child) in o.iter().take(50) {
                let val = match child {
                    Value::Array(a) => {
                        Value::Array(a.iter().take(50).map(|x| bounded_scalar(Some(x))).collect())
                    }
                    other => bounded_scalar(Some(other)),
                };
                m.insert(slice_chars(k, 200), val);
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

pub fn project_site_setting(raw: &Value, description_limit: usize) -> Value {
    let setting = setting_name(raw);
    let mut def = raw.as_object().cloned().unwrap_or_default();
    def.insert("setting".into(), json!(setting));
    let blocked = is_blocked_setting(&Value::Object(def));
    let ty = coal_nn(&[get(raw, "type")])
        .map(|v| js_string(&v))
        .unwrap_or_else(|| "string".into())
        .to_lowercase();
    let blocked_type = [
        "upload",
        "uploaded_image_list",
        "uploaded-image-list",
        "objects",
    ]
    .contains(&ty.as_str());
    let value = get(raw, "value");
    let rc = get(raw, "requires_confirmation");
    json!({
        "setting": setting,
        "humanized_name": bounded(get(raw, "humanized_name"), 500),
        "description": bounded(get(raw, "description"), description_limit.min(4000)),
        "category": nul(get(raw, "category")),
        "subcategory": coal_or(&[get(raw, "subcategory"), get(raw, "primary_area")], Value::Null),
        "plugin": nul(get(raw, "plugin")),
        "type": nul(get(raw, "type")),
        "value": if blocked { Value::Null } else { nul(value) },
        "default": if blocked { Value::Null } else { nul(get(raw, "default")) },
        "secret": blocked,
        "configured": match get(raw, "configured") {
            Some(Value::Bool(b)) => *b,
            _ => !matches!(value, None | Some(Value::Null)) && value != Some(&json!("")),
        },
        "overridden": is_setting_overridden(raw),
        "valid_values": limited_array(get(raw, "valid_values"), 200),
        "min": get(raw, "min").filter(|v| v.is_number()).cloned().unwrap_or(Value::Null),
        "max": get(raw, "max").filter(|v| v.is_number()).cloned().unwrap_or(Value::Null),
        "mandatory_values": limited_array(get(raw, "mandatory_values"), 200),
        "requires_confirmation": requires_confirmation(rc),
        "requires_confirmation_type": match rc { Some(Value::String(s)) => json!(slice_chars(s, 100)), _ => Value::Null },
        "depends_on": limited_array(get(raw, "depends_on"), 50),
        "depends_behavior": bounded(get(raw, "depends_behavior"), 100),
        "depends_on_values": limited_record(get(raw, "depends_on_values")),
        "themeable": get(raw, "themeable") == Some(&Value::Bool(true)),
        "editable_by_this_tool": !blocked && !blocked_type,
        "blocked_reason": if blocked { json!("sensitive_setting_out_of_scope") } else if blocked_type { json!("unsupported_setting_type") } else { Value::Null },
    })
}

// ---- list_categories ----

fn check_int(
    v: &Value,
    path: &str,
    min: Option<(f64, bool)>,
    nullable: bool,
    issues: &mut Vec<(String, String)>,
) {
    match v {
        Value::Null if nullable => {}
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.fract() != 0.0 {
                issues.push((
                    path.into(),
                    "Invalid input: expected int, received number".into(),
                ));
            } else if let Some((m, inclusive)) = min {
                if (inclusive && f < m) || (!inclusive && f <= m) {
                    issues.push((
                        path.into(),
                        format!(
                            "Too small: expected number to be {}{m}",
                            if inclusive { ">=" } else { ">" }
                        ),
                    ));
                }
            }
        }
        other => issues.push((
            path.into(),
            format!(
                "Invalid input: expected number, received {}",
                type_of(other)
            ),
        )),
    }
}

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// `categoryDirectoryOutputSchema.parse`: returns zod-style issues.
pub fn validate_category_records(cats: &[Value]) -> Vec<(String, String)> {
    let mut issues = Vec::new();
    for (i, c) in cats.iter().enumerate() {
        let p = |k: &str| format!("categories.{i}.{k}");
        check_int(&c["pid"], &p("pid"), Some((0.0, false)), true, &mut issues);
        check_int(
            &c["parent_category_id"],
            &p("parent_category_id"),
            Some((0.0, false)),
            true,
            &mut issues,
        );
        if !c["read_restricted"].is_boolean() {
            issues.push((
                p("read_restricted"),
                format!(
                    "Invalid input: expected boolean, received {}",
                    type_of(&c["read_restricted"])
                ),
            ));
        }
        check_int(
            &c["topic_count"],
            &p("topic_count"),
            Some((0.0, true)),
            false,
            &mut issues,
        );
        check_int(
            &c["post_count"],
            &p("post_count"),
            Some((0.0, true)),
            false,
            &mut issues,
        );
        if let Some(Value::Array(perms)) = c.get("perms") {
            for (j, perm) in perms.iter().enumerate() {
                check_int(
                    &perm["gid"],
                    &format!("categories.{i}.perms.{j}.gid"),
                    Some((0.0, true)),
                    false,
                    &mut issues,
                );
                check_int(
                    &perm["perm"],
                    &format!("categories.{i}.perms.{j}.perm"),
                    None,
                    false,
                    &mut issues,
                );
            }
        }
    }
    issues
}

pub async fn list_categories(ctx: &Ctx, a: &Args) -> R {
    let res: anyhow::Result<Out> = async {
        let (_, client) = ctx.site.ensure_selected()?;
        let opts = TraversalOptions {
            deadline_ms: a.i64("deadline_ms"),
            max_pages: a.i64("max_pages"),
            max_requests: a.i64("max_requests"),
            max_results: a.i64("max_results"),
            ..Default::default()
        };
        let authenticated = ctx.site.auth_type(None) != "none";
        let result = fetch_all_categories(&client, authenticated, a.str("term"), &opts).await?;
        if result.meta.get("truncated_reason").and_then(Value::as_str) == Some("upstream_error")
            && result
                .meta
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| e.starts_with("Malformed"))
        {
            return Ok(json_error(
                "Failed to list categories: malformed upstream category record",
                Some(json!({ "code": "malformed_upstream_response" })),
            ));
        }
        let issues = validate_category_records(&result.categories);
        if !issues.is_empty() {
            return Ok(validation_issues(issues));
        }
        Ok(structured_response(
            json!({ "categories": result.categories, "meta": result.meta }),
        ))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to list categories", &e)))
}

pub async fn list_site_settings(ctx: &Ctx, a: &Args) -> R {
    let overridden_only = a.flag("overridden_only");
    let offset = a.i64("offset").unwrap_or(0).max(0) as usize;
    let limit = a.i64("limit").unwrap_or(100).max(0) as usize;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_admin(&ctx.site) {
            return Ok(e);
        }
        let (_, client) = ctx.site.ensure_selected()?;
        let cats: Option<Vec<String>> =
            a.strings("categories").map(|v| v.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect());
        let names: Option<Vec<String>> = a.strings("names").map(|v| v.into_iter().filter(|s| !s.is_empty()).collect());
        let plugin = a.str("plugin").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let to_arr = |v: &Option<Vec<String>>| v.as_ref().filter(|x| !x.is_empty()).map(|x| json!(x));
        let q = query_string(&[("categories", to_arr(&cats)), ("plugin", plugin.map(Value::String)), ("names", to_arr(&names))]);
        let data = client.get(&format!("/admin/site_settings.json{q}")).await?;
        let requested: Option<Vec<String>> = names.clone().filter(|n| !n.is_empty());
        let mut by_name = Map::new();
        for s in arr(get(&data, "site_settings")) {
            let name = setting_name(s);
            if requested.as_ref().is_none_or(|r| r.contains(&name)) {
                by_name.insert(name, s.clone());
            }
        }
        let all: Vec<Value> = by_name.into_iter().map(|(_, v)| v).collect();
        let source: Vec<&Value> = all.iter().filter(|s| !overridden_only || is_setting_overridden(s)).collect();
        let rows: Vec<Value> = source.iter().skip(offset).take(limit).map(|s| project_site_setting(s, ctx.max_read())).collect();
        let has_more = offset + rows.len() < source.len();
        let n = rows.len();
        Ok(json_response(json!({
            "site_settings": rows,
            "meta": {
                "offset": offset, "limit": limit, "returned": n, "total": source.len(),
                "total_before_local_filter": all.len(), "overridden_only": overridden_only,
                "has_more": has_more, "next_offset": if has_more { json!(offset + n) } else { Value::Null },
            },
        })))
    }
    .await;
    Ok(res.unwrap_or_else(|e| upstream_error("Failed to list site settings", &e)))
}

pub async fn manage_user_activation(ctx: &Ctx, a: &Args) -> R {
    let username = a.str("username").unwrap_or_default().to_string();
    let action = a.str("action").unwrap_or_default().to_string();
    if a.get("confirm") != Some(&Value::Bool(true)) {
        return Ok(json_error("confirm must be true", None));
    }
    if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes) {
        return Ok(e);
    }
    if let Some(e) = require_admin(&ctx.site) {
        return Ok(e);
    }
    let actions: Vec<String> = if action == "activate_and_approve" {
        vec!["activate".into(), "approve".into()]
    } else {
        vec![action.clone()]
    };
    let res: anyhow::Result<()> = async {
        let (base, client) = ctx.site.ensure_selected()?;
        with_rate_limit(&format!("administration:{base}"), 1000, async {
            for op in &actions {
                client
                    .put(
                        &format!("/admin/users/{}/{op}.json", encode_component(&username)),
                        json!({}),
                    )
                    .await?;
            }
            anyhow::Ok(())
        })
        .await
    }
    .await;
    Ok(match res {
        Ok(()) => json_response(
            json!({ "username": username, "requested_action": action, "completed_actions": actions, "success": true }),
        ),
        Err(e) => mutation_error(
            &format!("Failed to {} user {username}", action.replace('_', " ")),
            &e,
        ),
    })
}

fn exact_setting(data: &Value, name: &str) -> Option<Value> {
    let m = arr(get(data, "site_settings"))
        .iter()
        .filter(|s| setting_name(s) == name)
        .next_back()?;
    let mut o = m.as_object().cloned().unwrap_or_default();
    o.insert("setting".into(), json!(name));
    Some(Value::Object(o))
}

fn truthy_setting(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(true)) => true,
        Some(Value::Number(n)) if n.as_f64() == Some(1.0) => true,
        other => {
            let s = match other {
                None => "undefined".to_string(),
                Some(v) => js_string(v),
            }
            .to_lowercase();
            ["true", "1", "yes"].contains(&s.as_str())
        }
    }
}

pub async fn update_site_setting(ctx: &Ctx, a: &Args) -> R {
    let mut attempted = false;
    let res: anyhow::Result<Out> = async {
        if let Some(e) = require_write(&ctx.site, ctx.opts.allow_writes).or_else(|| require_admin(&ctx.site)) {
            return Ok(e);
        }
        let setting = a.str("setting").unwrap_or_default().to_string();
        let operation = a.str("operation").unwrap_or_default().to_string();
        let value = a.raw("value").cloned();
        if operation == "set" && value.is_none() {
            return Ok(json_error("value is required for set", Some(json!({ "code": "invalid_parameters" }))));
        }
        if operation == "reset_to_default" && value.is_some() {
            return Ok(json_error("value is forbidden for reset_to_default", Some(json!({ "code": "invalid_parameters" }))));
        }
        let (base, client) = ctx.site.ensure_selected()?;
        let path = format!("/admin/site_settings.json{}", query_string(&[("names", Some(json!([setting])))]));
        let before = client.get(&path).await?;
        let Some(mut def) = exact_setting(&before, &setting) else {
            return Ok(json_error("The exact setting is not visible or configurable", Some(json!({ "code": "setting_unavailable" }))));
        };
        let deps: Vec<String> = arr(get(&def, "depends_on"))
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|n| SETTING_NAME.is_match(n))
            .take(50)
            .map(str::to_string)
            .collect();
        if !deps.is_empty() {
            let mut names = vec![setting.clone()];
            names.extend(deps.iter().cloned());
            let dep_data = client.get(&format!("/admin/site_settings.json{}", query_string(&[("names", Some(json!(names)))]))).await?;
            let Some(d) = exact_setting(&dep_data, &setting) else {
                return Ok(json_error(
                    "The exact setting is no longer visible or configurable",
                    Some(json!({ "code": "setting_unavailable" })),
                ));
            };
            def = d;
            let mut defs = Map::new();
            for item in arr(get(&dep_data, "site_settings")) {
                let mut o = item.as_object().cloned().unwrap_or_default();
                let n = setting_name(item);
                o.insert("setting".into(), json!(n));
                defs.insert(n, Value::Object(o));
            }
            let allowed_by_name = match get(&def, "depends_on_values") {
                Some(Value::Object(o)) => o.clone(),
                _ => Map::new(),
            };
            let unsatisfied: Vec<String> = deps
                .iter()
                .filter(|name| {
                    let Some(parent) = defs.get(*name) else { return false };
                    if is_blocked_setting(parent) {
                        return false;
                    }
                    match allowed_by_name.get(*name) {
                        Some(Value::Array(allowed)) => {
                            let pv = js_string(&parent.get("value").cloned().unwrap_or(json!("undefined")));
                            !allowed.iter().map(js_string).any(|s| s == pv)
                        }
                        _ => !truthy_setting(parent.get("value")),
                    }
                })
                .cloned()
                .collect();
            if !unsatisfied.is_empty() {
                let mut safe = Map::new();
                for (k, v) in allowed_by_name.iter().take(50) {
                    let vals = match v {
                        Value::Array(a) => Value::Array(a.iter().take(50).map(|x| json!(slice_chars(&js_string(x), 1000))).collect()),
                        _ => json!([]),
                    };
                    safe.insert(slice_chars(k, 200), vals);
                }
                let behavior = slice_chars(&coal_nn(&[get(&def, "depends_behavior")]).map(|v| js_string(&v)).unwrap_or_default(), 100);
                return Ok(json_error(
                    "The site setting's declared dependency is not satisfied",
                    Some(json!({
                        "code": "precondition_failed", "setting": setting, "depends_on": deps,
                        "depends_behavior": if behavior.is_empty() { Value::Null } else { json!(behavior) },
                        "depends_on_values": safe, "unsatisfied_dependencies": unsatisfied,
                    })),
                ));
            }
        }
        if is_blocked_setting(&def) {
            return Ok(json_error("Sensitive settings are outside this tool's scope", Some(json!({ "code": "sensitive_setting_out_of_scope" }))));
        }
        let ty = coal_nn(&[get(&def, "type")]).map(|v| js_string(&v)).unwrap_or_default().to_lowercase();
        if ["upload", "uploaded_image_list", "uploaded-image-list", "objects"].contains(&ty.as_str()) {
            return Ok(json_error("This setting type is outside this tool's scope", Some(json!({ "code": "unsupported_setting_type" }))));
        }
        if normalize_for_comparison(a.raw("expected_current_value")) != normalize_for_comparison(get(&def, "value")) {
            return Ok(json_error("The site setting changed since it was read", Some(json!({ "code": "precondition_failed", "setting": setting }))));
        }
        if requires_confirmation(get(&def, "requires_confirmation")) && a.get("confirm_required_setting") != Some(&Value::Bool(true)) {
            return Ok(json_error(
                "This setting requires confirm_required_setting=true",
                Some(json!({ "code": "confirmation_required", "setting": setting })),
            ));
        }
        let desired = if operation == "reset_to_default" { def.get("default").cloned() } else { value.clone() };
        let Some(desired) = desired else {
            return Ok(json_error("The setting has no visible default to reset to", Some(json!({ "code": "setting_unavailable" }))));
        };
        if let Some(msg) = validate_setting_value(&def, &desired) {
            return Ok(json_error(msg, Some(json!({ "code": "invalid_parameters", "setting": setting }))));
        }
        if normalize_for_comparison(Some(&desired)) == normalize_for_comparison(get(&def, "value")) {
            return Ok(json_error("The requested mutation is a no-op", Some(json!({ "code": "no_change", "setting": setting }))));
        }
        attempted = true;
        with_rate_limit(
            &format!("site-settings:{base}"),
            1000,
            client.put_no_retry(
                &format!("/admin/site_settings/{}.json", encode_component(&setting)),
                json!({ setting.clone(): serialize_setting_value(&desired) }),
            ),
        )
        .await?;
        let after_data = match client.get(&path).await {
            Ok(d) => d,
            Err(_) => {
                return Ok(json_error(
                    "The update outcome could not be verified because the exact re-read failed",
                    Some(json!({
                        "code": "outcome_unknown", "outcome_unknown": true, "setting": setting,
                        "guidance": "Re-read the affected site setting before retrying.",
                    })),
                ));
            }
        };
        let after = exact_setting(&after_data, &setting);
        match after {
            Some(after) if normalize_for_comparison(get(&after, "value")) == normalize_for_comparison(Some(&desired)) => {
                Ok(json_response(json!({
                    "updated": true, "setting": setting, "operation": operation,
                    "before": project_site_setting(&def, ctx.max_read()), "after": project_site_setting(&after, ctx.max_read()), "verified": true,
                })))
            }
            _ => Ok(json_error(
                "The update response could not be verified by an exact re-read",
                Some(json!({ "code": "verification_failed", "updated": false, "verified": false, "setting": setting })),
            )),
        }
    }
    .await;
    Ok(res.unwrap_or_else(|e| {
        let action = "Failed to update site setting";
        if !attempted || http_error(&e).is_some() {
            upstream_error(action, &e)
        } else {
            json_error(
                format!("{action}: the request failed after the update was attempted"),
                Some(json!({ "code": "outcome_unknown", "outcome_unknown": true, "guidance": "Re-read the affected site setting before retrying." })),
            )
        }
    }))
}
