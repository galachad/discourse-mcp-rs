import json
B = "/admin/plugins/discourse-workflows"
WF = {"workflow": {"id": 3, "name": "W", "created_by": {"id": 1, "username": "a", "x": 2}, "updated_by": None,
      "nodes": [{"id": "n1", "type": "trigger:manual", "name": "Start", "parameters": {"a": 1}}, {"id": "n2", "type": "action:log", "name": "Log"}, {"id": "n3", "type": "action:x", "name": "X"}],
      "connections": {"Start": {"main": [[{"node": "Log", "type": "main", "index": 0}]]}, "Log": {"main": [[], [{"node": "X", "type": "main", "index": 1}]]}}}}
cases = [
 {"name": "wf_reads", "rules": [
   {"path": r"workflows\.json", "body": {"workflows": [{"id": 1, "name": "a", "tags": ["t"], "nodes": [{"id": "x", "type": "trigger:topic", "name": "T", "extra": 1}, {"type": None}], "zz": 1}, {"id": 2}], "meta": {"total_rows_workflows": 2, "load_more_workflows": "/next"}}},
   {"path": r"workflows/3\.json", "body": WF}, {"path": r"workflows/4\.json", "body": {"id": 4, "connections": None}},
   {"path": "node-types", "body": {"node_types": {"trigger:manual": {"kind": "trigger", "label": "Manual", "manually_triggerable": True, "outputs": ["main", {"type": "error"}, {"x": 1}]}, "action:log": {"kind": "action", "ports": {"outputs": {"main": {}, "fail": {}}}, "identifier": "override"}}, "credential_types": ["c"], "expression_context": {"x": 1}}},
   {"path": "templates/t1", "body": {"template": {"id": "t1"}}}, {"path": "templates.json", "body": {"templates": []}},
   {"path": r"workflows/3/executions", "body": {"executions": [{"id": 9}]}}, {"path": r"executions\.json", "body": {"executions": [], "meta": {"load_more_executions": "c2"}}},
   {"path": r"executions/9", "body": {"execution": {"id": 9}}},
   {"path": r"versions\.json", "body": {"versions": [{"version_id": "v", "created_by": {"id": 1, "username": "a", "q": 1}, "published": True}, {"id": 2, "created_by": None}]}},
   {"path": "credentials", "body": {"credentials": [{"id": 1, "type": "http"}, {"id": 2, "credential_type": "smtp"}]}},
   {"path": "u/search", "body": {"users": [{"id": 1, "username": "Bob"}, {"id": 2, "username": "al"}]}},
   {"path": "categories", "body": {"category_list": {"categories": [{"id": 1, "name": "General", "slug": "general"}]}}},
   {"path": "tags", "body": {"tags": [{"text": "bobcat"}]}},
 ], "calls": [
   ["discourse_list_workflows", {}], ["discourse_list_workflows", {"filter": "x", "tags": ["a", "b"], "limit": 5, "cursor": "c", "exclude_id": "1", "trigger_type": "t"}],
   ["discourse_get_workflow", {"id": 3}], ["discourse_get_workflow", {"id": "4"}], ["discourse_get_workflow", {"id": "x"}],
   ["discourse_list_workflow_node_types", {}], ["discourse_list_workflow_node_types", {"kind": "trigger"}], ["discourse_list_workflow_node_types", {"identifier": "trigger:manual"}], ["discourse_list_workflow_node_types", {"manually_triggerable_only": True}],
   ["discourse_list_workflow_templates", {}], ["discourse_list_workflow_templates", {"id": "t1"}], ["discourse_list_workflow_templates", {"id": "BAD"}],
   ["discourse_list_workflow_executions", {}], ["discourse_list_workflow_executions", {"workflow_id": 3, "cursor": "c"}],
   ["discourse_get_workflow_execution", {"id": 9}], ["discourse_list_workflow_versions", {"workflow_id": "3"}],
   ["discourse_list_workflow_credentials", {"type": "smtp", "limit": 3}],
   ["discourse_resolve_workflow_entity", {"kind": "user", "query": "BO b"}], ["discourse_resolve_workflow_entity", {"kind": "user", "query": "b"}],
   ["discourse_resolve_workflow_entity", {"kind": "category", "query": "gen"}], ["discourse_resolve_workflow_entity", {"kind": "tag", "query": "bob"}]]},
 {"name": "wf_err", "rules": [{"path": r"workflows/1\.", "status": 404, "body": {}}, {"path": r"workflows/2\.", "status": 422, "body": {"errors": ["a", "b"]}}, {"path": r"workflows/5\.", "status": 429, "body": {}}], "calls": [
   ["discourse_get_workflow", {"id": 1}], ["discourse_get_workflow", {"id": 2}], ["discourse_get_workflow", {"id": 5}]]},
 {"name": "wf_eval", "rules": [{"path": "evaluate", "body": {"result": 2}}], "calls": [["discourse_evaluate_workflow_expression", {"node_id": "n", "template": "={{1+1}}", "workflow_id": "3", "junk": 1}]]},
 {"name": "wf_create", "rules": [{"path": "templates/t1", "body": {"template": {"nodes": [{"name": "A"}], "connections": [{"from": "A", "to": "B"}]}}}, {"path": "templates/t2", "body": {"nodes": [], "connections": {}}}, {"method": "POST", "path": r"workflows\.json", "body": WF}], "calls": [
   ["discourse_create_workflow", {"name": "W"}],
   ["discourse_create_workflow", {"name": "W", "nodes": [{"name": "A", "type": "t", "zz": 1, "id": "1"}]}],
   ["discourse_create_workflow", {"name": "W", "template_id": "t1", "nodes": [], "connections": []}],
   ["discourse_create_workflow", {"name": "W", "tags": ["x"], "static_data": {"k": 1}, "nodes": [{"name": "A", "type": "t", "zz": 1, "id": "1"}, {"name": "2", "type": "t"}], "connections": [{"from": "A", "to": "2", "output_index": 1}, {"from": "2", "to": "A", "type": "error", "input_index": 2}]}],
   ["discourse_create_workflow", {"name": "W", "nodes": [], "connections": {"A": {"main": [[{"node": "B", "type": "main", "index": 0, "x": 1}]]}}}],
   ["discourse_create_workflow", {"name": "W", "template_id": "t1"}], ["discourse_create_workflow", {"name": "W", "template_id": "t2"}]]},
 {"name": "wf_update", "rules": [{"method": "GET", "path": r"workflows/3\.json", "body": WF}, {"method": "PUT", "path": r"workflows/3\.json", "body": {"workflow": {"id": 3, "name": "U"}}}], "calls": [
   ["discourse_update_workflow", {"id": 3}],
   ["discourse_update_workflow", {"id": 3, "nodes": []}],
   ["discourse_update_workflow", {"id": 3, "nodes": [], "connections": [], "operations": [{"op": "remove_node", "id": "n1"}]}],
   ["discourse_update_workflow", {"id": 3, "name": "U", "published": True, "tags": [], "error_workflow_id": None}],
   ["discourse_update_workflow", {"id": 3, "published": False}],
   ["discourse_update_workflow", {"id": 3, "nodes": [{"name": "A", "type": "t"}], "connections": [{"from": "A", "to": "A"}]}],
   ["discourse_update_workflow", {"id": 3, "operations": [
      {"op": "add_node", "id": "n4", "node": {"name": "New", "type": "action:y", "q": 1}},
      {"op": "update_node_parameters", "name": "Log", "parameters": {"msg": "hi"}},
      {"op": "rename_node", "current_name": "X", "name": "Y"},
      {"op": "add_connection", "from": "n4", "to": "Y", "output_index": 2},
      {"op": "remove_connection", "from": "Start", "to": "Log", "type": "main"},
      {"op": "remove_node", "name": "Start"}]}],
   ["discourse_update_workflow", {"id": 3, "operations": [{"op": "remove_node"}]}],
   ["discourse_update_workflow", {"id": 3, "operations": [{"op": "rename_node", "name": "Z"}]}],
   ["discourse_update_workflow", {"id": 3, "operations": [{"op": "remove_node", "name": "missing"}]}],
   ["discourse_update_workflow", {"id": 3, "operations": [{"op": "rename_node", "id": "n1", "name": "Log"}]}],
   ["discourse_update_workflow", {"id": 3, "operations": [{"op": "add_node", "node": {"name": "Log", "type": "x", "id": "n9"}}]}],
   ["discourse_update_workflow", {"id": 3, "operations": []}]]},
 {"name": "wf_mut", "rules": [{"path": ".", "body": {"execution": {"id": 5, "workflow_id": 3}}}], "calls": [
   ["discourse_delete_workflow", {"id": "3"}], ["discourse_discard_workflow_draft", {"id": 3}],
   ["discourse_restore_workflow_version", {"workflow_id": 3, "version_id": "123e4567-e89b-12d3-a456-426614174000"}], ["discourse_restore_workflow_version", {"workflow_id": 3, "version_id": "nope"}],
   ["discourse_run_workflow", {"trigger_node_id": "n1", "workflow_id": 3, "trigger_data": {"a": 1}}], ["discourse_run_workflow_step", {"workflow_id": "3", "node_id": "n2"}],
   ["discourse_update_workflow_pin_data", {"workflow_id": 3, "node_name": "Log", "items": [{"json": {"a": 1}, "x": 2}]}], ["discourse_update_workflow_pin_data", {"workflow_id": 3, "node_name": "Log"}]]},
 {"name": "wf_user", "auth": "user", "rules": [], "calls": [["discourse_list_workflows", {}], ["discourse_delete_workflow", {"id": 1}]]},
]
json.dump(cases, open("cases_workflows.json", "w"))
