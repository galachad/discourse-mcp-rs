//! The built-in tool catalog: names, titles, descriptions, input/output JSON
//! schemas and annotations exactly as published by the original server, plus
//! registration metadata (toolset membership and availability gate).

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::ctx::Options;

pub const BUILTIN_TOOLSETS: &[&str] = &[
    "site",
    "search",
    "topics",
    "users",
    "chat",
    "drafts",
    "uploads",
    "data_explorer",
    "private_messages",
    "activity",
    "administration",
    "site_settings",
    "webhooks",
    "themes",
    "groups",
    "tag_groups",
    "moderation",
    "workflows",
    "ai_agents",
    "ai_custom_tools",
    "ai_features",
    "analytics",
    "ai_insights",
];

pub const OPT_IN_TOOLSETS: &[&str] = &[
    "activity",
    "administration",
    "site_settings",
    "webhooks",
    "themes",
    "groups",
    "tag_groups",
    "moderation",
    "workflows",
    "ai_agents",
    "ai_custom_tools",
    "ai_features",
    "analytics",
    "ai_insights",
];

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Always,
    WritesEnabled,
    SiteSelection,
}

#[derive(Debug, Deserialize)]
pub struct Entry {
    pub availability: Availability,
    pub toolsets: Vec<String>,
    pub tool: Value,
}

impl Entry {
    pub fn name(&self) -> &str {
        self.tool["name"].as_str().unwrap_or_default()
    }
    pub fn input_schema(&self) -> &Value {
        &self.tool["inputSchema"]
    }
}

pub static CATALOG: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/catalog.json")).expect("valid embedded catalog")
});

static BY_NAME: LazyLock<HashMap<String, usize>> = LazyLock::new(|| {
    CATALOG
        .iter()
        .enumerate()
        .map(|(i, e)| (e.name().to_string(), i))
        .collect()
});

pub fn entry(name: &str) -> Option<&'static Entry> {
    BY_NAME.get(name).map(|i| &CATALOG[*i])
}

/// Parse a toolset selection (comma-separated string or list) into a
/// de-duplicated, validated list. `all` expands to every built-in toolset.
pub fn parse_toolsets(values: &[String], source: &str) -> anyhow::Result<Vec<String>> {
    let items: Vec<String> = values
        .iter()
        .flat_map(|v| v.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        anyhow::bail!("Invalid toolsets {source}: Select at least one built-in toolset");
    }
    if items.iter().any(|s| s == "all") {
        return Ok(BUILTIN_TOOLSETS.iter().map(|s| s.to_string()).collect());
    }
    let mut out: Vec<String> = Vec::new();
    let mut errors = Vec::new();
    for c in items {
        if !BUILTIN_TOOLSETS.contains(&c.as_str()) {
            errors.push(format!(
                "Unknown built-in toolset '{c}'. Expected one of: {}, all",
                BUILTIN_TOOLSETS.join(", ")
            ));
            continue;
        }
        if !out.contains(&c) {
            out.push(c);
        }
    }
    if !errors.is_empty() {
        anyhow::bail!("Invalid toolsets {source}: {}", errors.join("; "));
    }
    Ok(out)
}

/// Registration-time filtering, in canonical order (definition.ts).
pub fn registered(opts: &Options) -> Vec<&'static Entry> {
    CATALOG
        .iter()
        .filter(|e| {
            let opt_in_only = e
                .toolsets
                .iter()
                .all(|t| OPT_IN_TOOLSETS.contains(&t.as_str()));
            match &opts.toolsets {
                None if opt_in_only => return false,
                Some(sel)
                    if e.availability != Availability::SiteSelection
                        && !e.toolsets.iter().any(|t| sel.contains(t)) =>
                {
                    return false;
                }
                _ => {}
            }
            if e.availability == Availability::WritesEnabled && !opts.allow_writes {
                return false;
            }
            if e.availability == Availability::SiteSelection && opts.hide_select_site {
                return false;
            }
            true
        })
        .collect()
}

static VALIDATORS: LazyLock<
    std::sync::Mutex<HashMap<String, std::sync::Arc<jsonschema::Validator>>>,
> = LazyLock::new(Default::default);

fn validator(name: &str, schema: &Value) -> Option<std::sync::Arc<jsonschema::Validator>> {
    let mut cache = VALIDATORS.lock().unwrap();
    if let Some(v) = cache.get(name) {
        return Some(v.clone());
    }
    let mut s = schema.clone();
    if let Value::Object(m) = &mut s {
        m.remove("$schema");
    }
    let v = std::sync::Arc::new(
        jsonschema::options()
            .with_draft(jsonschema::Draft::Draft7)
            .build(&s)
            .ok()?,
    );
    cache.insert(name.to_string(), v.clone());
    Some(v)
}

/// Validate arguments against the tool's JSON schema, then reproduce zod's
/// parse behaviour: strip unknown top-level keys for non-strict objects and
/// apply top-level defaults.
pub fn prepare_args(name: &str, schema: &Value, args: Value) -> Result<Map<String, Value>, String> {
    let args = if args.is_null() {
        Value::Object(Map::new())
    } else {
        args
    };
    if let Some(v) = validator(name, schema) {
        let errors = zod_messages(
            schema,
            v.iter_errors(&args)
                .flat_map(|e| zod_issues(schema, schema, 0, &e))
                .collect(),
        );
        if !errors.is_empty() {
            return Err(format!(
                "Invalid arguments for tool {name}: {}",
                errors.join("\n")
            ));
        }
    }
    let mut m = match args {
        Value::Object(m) => m,
        _ => {
            return Err(format!(
                "Invalid arguments for tool {name}: expected object"
            ));
        }
    };
    let props = schema.get("properties").and_then(Value::as_object);
    if let Some(props) = props {
        if schema.get("additionalProperties").is_none() {
            m.retain(|k, _| props.contains_key(k));
        }
        for (k, p) in props {
            if !m.contains_key(k) {
                if let Some(d) = p.get("default") {
                    m.insert(k.clone(), d.clone());
                }
            }
        }
    }
    Ok(m)
}

fn type_name(v: Option<&Value>) -> &'static str {
    match v {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

/// Walk `schema` along a JSON-pointer-like list of instance segments.
fn subschema<'a>(schema: &'a Value, segs: &[String]) -> Option<&'a Value> {
    let mut cur = schema;
    for s in segs {
        cur = if let (Ok(i), Some(items)) = (s.parse::<usize>(), cur.get("items")) {
            match items {
                Value::Array(list) => list.get(i)?,
                other => other,
            }
        } else if let Some(p) = cur.get("properties").and_then(|p| p.get(s)) {
            p
        } else if let Some(ap) = cur.get("additionalProperties").filter(|v| v.is_object()) {
            ap
        } else {
            return None;
        };
    }
    Some(cur)
}

fn expected_of(s: &Value) -> String {
    if let Some(Value::Array(opts)) = s.get("enum") {
        return format!(
            "Invalid option: expected one of {}",
            opts.iter()
                .map(|o| o.to_string())
                .collect::<Vec<_>>()
                .join("|")
        );
    }
    if let Some(c) = s.get("const") {
        return format!("Invalid input: expected {c}");
    }
    let t = match s.get("type") {
        Some(Value::String(t)) => t.as_str(),
        _ => return "Invalid input".into(),
    };
    let t = if t == "array" && s.get("items").is_some_and(Value::is_array) {
        "tuple"
    } else if t == "integer" {
        "number"
    } else if t == "object"
        && s.get("properties").is_none()
        && s.get("additionalProperties").is_some_and(Value::is_object)
    {
        "record"
    } else {
        t
    };
    format!("Invalid input: expected {t}, received undefined")
}

fn dot_path(segs: &[String]) -> String {
    let mut out = String::new();
    for s in segs {
        if s.parse::<usize>().is_ok() {
            out.push_str(&format!("[{s}]"));
        } else if out.is_empty() {
            out.push_str(s);
        } else {
            out.push('.');
            out.push_str(s);
        }
    }
    out
}

fn num_text(v: &Value) -> String {
    v.to_string()
}

struct Issue {
    segs: Vec<String>,
    tag: u8, // 0 = other, 1 = type, 2 = enum
    text: String,
    kw: usize, // keyword position within its subschema (zod check order)
}

/// Order and de-duplicate issues the way zod reports them: one type/enum
/// issue per path, in schema property order.
fn zod_messages(schema: &Value, mut issues: Vec<Issue>) -> Vec<String> {
    let paths: Vec<Vec<String>> = issues.iter().map(|i| i.segs.clone()).collect();
    let best = |p: &Vec<String>| {
        issues
            .iter()
            .filter(|i| &i.segs == p)
            .map(|i| i.tag)
            .max()
            .unwrap_or(0)
    };
    let keep: Vec<u8> = paths.iter().map(best).collect();
    let mut idx = 0;
    issues.retain(|i| {
        let k = keep[idx];
        idx += 1;
        k == 0 || i.tag == k
    });
    let order: Vec<&String> = schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|m| m.keys().collect())
        .unwrap_or_default();
    let pos = |i: &Issue| {
        i.segs
            .first()
            .and_then(|f| order.iter().position(|k| *k == f))
            .unwrap_or(usize::MAX)
    };
    let mut seen: Vec<Vec<String>> = Vec::new();
    let mut keyed: Vec<(usize, usize, usize, Issue)> = issues
        .into_iter()
        .map(|i| {
            let g = seen.iter().position(|s| *s == i.segs).unwrap_or_else(|| {
                seen.push(i.segs.clone());
                seen.len() - 1
            });
            (pos(&i), g, i.kw, i)
        })
        .collect();
    keyed.sort_by_key(|k| (k.0, k.1, k.2));
    let mut issues: Vec<Issue> = keyed.into_iter().map(|k| k.3).collect();
    issues.dedup_by(|a, b| a.text == b.text);
    issues.into_iter().map(|i| i.text).collect()
}

fn aborting(e: &jsonschema::ValidationError) -> bool {
    use jsonschema::error::ValidationErrorKind as K;
    matches!(
        e.kind(),
        K::Type { .. }
            | K::Required { .. }
            | K::Constant { .. }
            | K::Enum { .. }
            | K::AdditionalProperties { .. }
            | K::AnyOf { .. }
            | K::OneOfNotValid { .. }
            | K::OneOfMultipleValid { .. }
    )
}

/// Expand union failures like zod v4: when exactly one branch failed only on
/// non-aborting checks, report that branch's issues; otherwise "Invalid input".
#[allow(clippy::only_used_in_recursion)]
fn zod_issues(
    root: &Value,
    lookup: &Value,
    prefix: usize,
    e: &jsonschema::ValidationError,
) -> Vec<Issue> {
    use jsonschema::error::ValidationErrorKind as K;
    let context = match e.kind() {
        K::AnyOf { context } | K::OneOfNotValid { context } => Some(context),
        _ => None,
    };
    if let Some(context) = context {
        let segs = segs_of(e);
        let union = subschema(lookup, &segs[prefix..]);
        let variants = union
            .and_then(|u| u.get("anyOf").or_else(|| u.get("oneOf")))
            .and_then(Value::as_array);
        // zod `.nullable()` is not a union: a non-null value reports the inner schema's issues.
        if let Some(vars) = variants
            && vars.len() == 2
            && let Some(null_ix) = vars.iter().position(|v| {
                v.get("type") == Some(&Value::String("null".into()))
                    && v.as_object().is_some_and(|m| m.len() == 1)
            })
        {
            let other = 1 - null_ix;
            return context[other]
                .iter()
                .flat_map(|ce| zod_issues(root, &vars[other], segs.len(), ce))
                .collect();
        }
        let live: Vec<usize> = (0..context.len())
            .filter(|i| !context[*i].iter().any(aborting))
            .collect();
        if let (Some(vars), [only]) = (variants, live.as_slice()) {
            if let Some(var) = vars.get(*only) {
                return context[*only]
                    .iter()
                    .flat_map(|ce| zod_issues(root, var, segs.len(), ce))
                    .collect();
            }
        }
    }
    vec![zod_issue(lookup, prefix, e)]
}

fn segs_of(e: &jsonschema::ValidationError) -> Vec<String> {
    e.instance_path()
        .to_string()
        .split('/')
        .skip(1)
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect()
}

/// Render a JSON-schema validation error the way zod v4 + the MCP SDK do.
fn zod_issue(schema: &Value, prefix: usize, e: &jsonschema::ValidationError) -> Issue {
    use jsonschema::error::{TypeKind, ValidationErrorKind as K};
    let mut segs = segs_of(e);
    let instance = e.instance();
    let sub = subschema(schema, segs.get(prefix..).unwrap_or(&[]));
    let tag = match e.kind() {
        K::Type { .. } => 1,
        K::Enum { .. } | K::Constant { .. } => 2,
        _ => 0,
    };
    let bound = |op: &str, kind: &str, limit: &Value| {
        let k = if limit
            .as_f64()
            .is_some_and(|l| l.abs() == 9007199254740991.0)
        {
            "int"
        } else {
            "number"
        };
        format!("{kind}: expected {k} to be {op}{}", num_text(limit))
    };
    let text = match e.kind() {
        K::Required { property } => {
            let prop = property.as_str().unwrap_or_default().to_string();
            segs.push(prop.clone());
            match sub
                .and_then(|s| s.get("properties"))
                .and_then(|p| p.get(&prop))
            {
                Some(ps) => expected_of(ps),
                None => "Invalid input".into(),
            }
        }
        K::Type { kind } => {
            let expected = match kind {
                TypeKind::Single(t) => t.to_string(),
                TypeKind::Multiple(_) => String::new(),
            };
            if expected.is_empty() {
                "Invalid input".into()
            } else if sub.is_some_and(|s| s.get("const").is_some() || s.get("enum").is_some()) {
                expected_of(sub.unwrap())
            } else if expected == "object"
                && sub.is_some_and(|s| {
                    s.get("properties").is_none()
                        && s.get("additionalProperties").is_some_and(Value::is_object)
                })
            {
                format!(
                    "Invalid input: expected record, received {}",
                    type_name(Some(instance.as_ref()))
                )
            } else if expected == "array"
                && sub.is_some_and(|s| s.get("items").is_some_and(Value::is_array))
            {
                format!(
                    "Invalid input: expected tuple, received {}",
                    type_name(Some(instance.as_ref()))
                )
            } else if expected == "integer" && instance.is_number() {
                "Invalid input: expected int, received number".into()
            } else {
                let exp = if expected == "integer" {
                    "number".to_string()
                } else {
                    expected
                };
                format!(
                    "Invalid input: expected {exp}, received {}",
                    type_name(Some(instance.as_ref()))
                )
            }
        }
        K::Minimum { limit } => bound(">=", "Too small", limit),
        K::ExclusiveMinimum { limit } => bound(">", "Too small", limit),
        K::Maximum { limit } => bound("<=", "Too big", limit),
        K::ExclusiveMaximum { limit } => bound("<", "Too big", limit),
        K::MinLength { .. }
            if segs.len() >= 3
                && segs[segs.len() - 3] == "fields"
                && segs.last().is_some_and(|l| l == "value") =>
        {
            "Text replacement value cannot be empty; use operation=delete".into()
        }
        K::MinLength { limit } => {
            format!("Too small: expected string to have >={limit} characters")
        }
        K::MaxLength { limit } => format!("Too big: expected string to have <={limit} characters"),
        K::MinItems { limit } if segs.last().is_some_and(|l| l == "permissions") && *limit == 1 => {
            "permissions must contain at least one complete group policy".into()
        }
        K::MinItems { limit } => format!("Too small: expected array to have >={limit} items"),
        K::MaxItems { limit } => format!("Too big: expected array to have <={limit} items"),
        K::MinProperties { limit } => format!("Too small: expected object to have >={limit} keys"),
        K::MaxProperties { limit } => format!("Too big: expected object to have <={limit} keys"),
        K::Enum { options } => match options.as_ref() {
            Value::Array(o) => {
                format!(
                    "Invalid option: expected one of {}",
                    o.iter()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                        .join("|")
                )
            }
            _ => "Invalid option".into(),
        },
        K::Constant { expected_value } => format!("Invalid input: expected {expected_value}"),
        K::AdditionalProperties { unexpected } => {
            let keys = unexpected
                .iter()
                .map(|k| format!("\"{k}\""))
                .collect::<Vec<_>>()
                .join(", ");
            if unexpected.len() == 1 {
                format!("Unrecognized key: {keys}")
            } else {
                format!("Unrecognized keys: {keys}")
            }
        }
        K::Format { format } => match format.as_str() {
            "email" => "Invalid email address".into(),
            "uri" => "Invalid URL".into(),
            "date-time" => "Invalid ISO datetime".into(),
            "uuid" => "Invalid UUID".into(),
            f => format!("Invalid {f}"),
        },
        // zod string formats carry their own pattern; report them as the format.
        K::Pattern { .. }
            if sub.and_then(|s| s.get("format")).and_then(Value::as_str) == Some("uuid") =>
        {
            "Invalid UUID".into()
        }
        K::Pattern { .. }
            if sub.and_then(|s| s.get("format")).and_then(Value::as_str) == Some("email") =>
        {
            "Invalid email address".into()
        }
        K::Pattern { pattern } => match pattern.as_str() {
            r"^\d{4}-\d{2}-\d{2}$" => "Expected YYYY-MM-DD".into(),
            r"^\d+$" => "ID must be numeric".into(),
            r"^[a-zA-Z0-9_-]+$" => {
                "tool_name may contain letters, numbers, underscore, and hyphen".into()
            }
            r"^-?[1-9]\d*$" => "Agent ID must be a nonzero integer".into(),
            p if p.starts_with(r"^(?:[A-Za-z0-9_'+\-]+\.)*") => "Invalid email address".into(),
            _ => format!("Invalid string: must match pattern /{pattern}/"),
        },
        _ => "Invalid input".into(),
    };
    let text = if segs.is_empty() {
        text
    } else {
        format!("{text} at {}", dot_path(&segs))
    };
    // zod string formats (url/email/...) are the base type, so they report first.
    let kw = if e.kind().keyword() == "format" {
        0
    } else {
        sub.and_then(Value::as_object)
            .and_then(|o| o.keys().position(|k| k == e.kind().keyword()))
            .map_or(usize::MAX, |p| p + 1)
    };
    Issue {
        segs,
        tag,
        text,
        kw,
    }
}

/// Registration notices emitted by registry.ts.
pub fn log_registration(ctx: &crate::ctx::Ctx) {
    let names: Vec<&str> = registered(&ctx.opts).iter().map(|e| e.name()).collect();
    if let Some(sel) = &ctx.opts.toolsets {
        for toolset in sel {
            let contributed = CATALOG
                .iter()
                .any(|e| e.toolsets.contains(toolset) && names.contains(&e.name()));
            if !contributed {
                ctx.logger.info(&format!(
                    "Toolset '{toolset}' registered no tools under the current write/tether configuration."
                ));
            }
        }
        if ctx.opts.tools_mode != crate::ctx::ToolsMode::DiscourseApiOnly {
            ctx.logger.info(
                "Built-in toolsets do not filter remote tools; use --tools_mode discourse_api_only for a closed built-in tool list.",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_loads_143_tools() {
        assert_eq!(CATALOG.len(), 143);
        assert!(entry("discourse_search").is_some());
    }

    #[test]
    fn default_catalog_counts_match_original() {
        let ro = registered(&Options::default());
        assert_eq!(ro.len(), 16);
        let rw = registered(&Options {
            allow_writes: true,
            ..Default::default()
        });
        assert_eq!(rw.len(), 32);
        let all: Vec<String> = BUILTIN_TOOLSETS.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            registered(&Options {
                allow_writes: true,
                toolsets: Some(all.clone()),
                ..Default::default()
            })
            .len(),
            143
        );
        assert_eq!(
            registered(&Options {
                toolsets: Some(all),
                ..Default::default()
            })
            .len(),
            68
        );
    }

    #[test]
    fn toolset_subset_keeps_select_site() {
        let o = Options {
            toolsets: Some(vec!["data_explorer".into()]),
            ..Default::default()
        };
        let names: Vec<&str> = registered(&o).iter().map(|e| e.name()).collect();
        assert_eq!(
            names,
            vec![
                "discourse_select_site",
                "discourse_get_query",
                "discourse_run_query"
            ]
        );
        let o = Options {
            toolsets: Some(vec!["data_explorer".into()]),
            hide_select_site: true,
            ..Default::default()
        };
        assert_eq!(registered(&o).len(), 2);
    }

    #[test]
    fn parse_toolsets_rules() {
        assert_eq!(
            parse_toolsets(&["search, topics,search".into()], "x").unwrap(),
            vec!["search", "topics"]
        );
        assert_eq!(
            parse_toolsets(&["all,search".into()], "x").unwrap().len(),
            BUILTIN_TOOLSETS.len()
        );
        assert!(parse_toolsets(&["nope".into()], "x").is_err());
        assert!(parse_toolsets(&[" , ".into()], "x").is_err());
    }

    #[test]
    fn prepare_args_validates_strips_and_defaults() {
        let e = entry("discourse_filter_topics").unwrap();
        let m = prepare_args(
            e.name(),
            e.input_schema(),
            serde_json::json!({"filter": "x"}),
        )
        .unwrap();
        assert_eq!(m["view"], "filtered");
        assert!(prepare_args(e.name(), e.input_schema(), serde_json::json!({"bogus": 1})).is_err());
        let s = entry("discourse_search").unwrap();
        let m = prepare_args(
            s.name(),
            s.input_schema(),
            serde_json::json!({"query": "q", "extra": 1}),
        )
        .unwrap();
        assert!(!m.contains_key("extra"));
        assert!(
            prepare_args(s.name(), s.input_schema(), serde_json::json!({"query": ""})).is_err()
        );
    }

    #[test]
    fn every_schema_compiles() {
        for e in CATALOG.iter() {
            assert!(
                validator(e.name(), e.input_schema()).is_some(),
                "{}",
                e.name()
            );
        }
    }
}
