import json
T = r"ai-tools"
IDX = {"ai_tools": [{"id": 1, "name": "A", "tool_name": "a", "description": "x" * 190, "summary": "s", "parameters": [{"name": "p", "type": "string", "required": True, "description": "long"}, {"type": "number"}], "secret_contracts": [{"alias": "k"}, {"alias": ""}, {}], "secret_bindings": [{"alias": "k", "ai_secret_id": 1}], "rag_uploads": [1], "script": "x", "updated_at": "t", "zz": 1}, {"id": 2}],
       "meta": {"presets": [{"preset_id": "empty_tool", "preset_name": "Empty", "script": "function invoke(p){ return http.get('x'); } // llm.generate(\n/* crypto.foo( */ sleep(1); weird.thing(); discourse.newThing (1); discourse.newThing(2)", "parameters": [], "summary": "y" * 300, "category": "c"},
                                    {"preset_id": "cat", "category": "c"}, {"preset_id": "emp", "script": ""}],
                "llms": [{"id": 1, "name": "L", "x": 1}], "ai_secrets": [{"id": 2, "name": "S", "value": "no"}], "settings": {"a": 1}}}
cases = [
 {"name": "ct_reads", "args": ["--toolsets", "all", "--allow_writes"], "rules": [
   {"path": T + r"\.json", "body": IDX}, {"path": T + r"/5/edit", "body": {"ai_tool": {"id": 5}}}, {"path": T + r"/5/export", "body": {"ai_tool": {"secret_bindings": [1], "x": [{"secret_bindings": 1}]}}}],
  "calls": [
   ["discourse_ai_list_custom_tools", {}], ["discourse_ai_get_custom_tool", {"id": "5"}], ["discourse_ai_export_custom_tool", {"id": 5}],
   ["discourse_ai_get_custom_tool_guide", {}], ["discourse_ai_get_custom_tool_guide", {"topic": "http"}], ["discourse_ai_get_custom_tool_guide", {"topic": "security", "preset_id": "zzz"}],
   ["discourse_ai_get_custom_tool_guide", {"topic": "preamble"}], ["discourse_ai_get_custom_tool_guide", {"topic": "presets"}],
   ["discourse_ai_get_custom_tool_guide", {"topic": "presets", "preset_id": "empty_tool"}], ["discourse_ai_get_custom_tool_guide", {"topic": "presets", "preset_id": "cat"}], ["discourse_ai_get_custom_tool_guide", {"topic": "presets", "preset_id": "nope"}],
   ["discourse_ai_get_custom_tool_guide", {"topic": "bogus"}],
   ["resources/read", {"uri": "discourse://ai/custom-tools/authoring-guide"}]]},
 *[{"name": f"ct_guide_{t}", "rules": [], "calls": [["discourse_ai_get_custom_tool_guide", {"topic": t}]]} for t in ["overview", "entrypoints", "parameters", "llm", "rag", "uploads", "chain", "secrets", "discourse", "context", "crypto", "limits"]],
 {"name": "ct_writes", "rules": [
   {"method": "GET", "path": T + r"/5/edit", "body": {"ai_tool": {"id": 5, "rag_uploads": [{"id": 3}]}}},
   {"method": "GET", "path": T + r"/6/edit", "body": {"ai_tool": {"id": 6, "rag_uploads": [{"id": "3"}]}}},
   {"method": "GET", "path": T + r"/7/edit", "body": {"ai_tool": {"id": 7}}},
   {"path": ".*ai-tools.*", "body": {"ok": True}}],
  "calls": [
   ["discourse_ai_create_custom_tool", {"script": "s", "name": "N", "tool_name": "t-1", "description": "d", "summary": "s", "parameters": [{"name": "a", "type": "string", "description": "d", "required": False, "enum": ["x", 1]}], "rag_llm_model_id": None}],
   ["discourse_ai_create_custom_tool", {"script": "s", "name": "N", "tool_name": "t 1", "description": "d", "summary": "s"}],
   ["discourse_ai_create_custom_tool", {"script": "s", "name": "N", "tool_name": "t", "description": "d", "summary": "s", "parameters": [{"name": "a", "type": "string", "description": "d", "required": False, "enum": ["1", 1]}]}],
   ["discourse_ai_create_custom_tool", {"script": "s", "name": "N", "tool_name": "t", "description": "d", "summary": "s", "parameters": [{"name": "a", "type": "obj", "description": "d", "required": False, "enum": []}]}],
   ["discourse_ai_update_custom_tool", {"id": 5}], ["discourse_ai_update_custom_tool", {"id": 5, "summary": "x", "name": "y"}], ["discourse_ai_update_custom_tool", {"id": 5, "rag_uploads": [{"id": 1}]}],
   ["discourse_ai_update_custom_tool", {"id": 6, "name": "y"}], ["discourse_ai_update_custom_tool", {"id": 7, "name": "y"}], ["discourse_ai_update_custom_tool", {"id": 0, "name": "y"}],
   ["discourse_ai_delete_custom_tool", {"id": 5}],
   ["discourse_ai_test_custom_tool", {"id": 5}], ["discourse_ai_test_custom_tool", {"id": 5, "parameters": {"b": 1, "1": 2}, "secret_bindings": [{"alias": "a", "ai_secret_id": None}], "script": "x"}],
   ["discourse_ai_import_custom_tool", {"ai_tool": {"summary": "s", "id": 3, "name": "N", "tool_name": "t", "description": "d", "script": "x", "created_at": "c"}}],
   ["discourse_ai_import_custom_tool", {"ai_tool": {"summary": "s", "name": "N", "tool_name": "t", "description": "d", "script": "x"}, "force": True}],
   ["discourse_ai_import_custom_tool", {"ai_tool": {"summary": "s", "name": "N", "tool_name": "t", "description": "d", "script": "x"}, "force": True, "confirm_force": True}],
   ["discourse_ai_import_custom_tool", {"ai_tool": {"summary": "s", "name": "N", "tool_name": "t", "description": "d", "script": "x", "bogus": 1}}],
   ["discourse_ai_import_custom_tool", {"ai_tool": {"summary": "s", "name": "N", "tool_name": "t", "description": "d", "script": "x", "parameters": [{"name": "a", "type": "string", "description": "d", "required": False, "enum": [1, 1]}]}}]]},
 {"name": "ct_null", "rules": [{"path": T + r"\.json", "body": None}], "calls": [["discourse_ai_list_custom_tools", {}], ["discourse_ai_get_custom_tool_guide", {"topic": "presets"}], ["discourse_ai_get_custom_tool_guide", {"topic": "preamble"}], ["resources/read", {"uri": "discourse://ai/custom-tools/authoring-guide"}]]},
 {"name": "ct_err", "rules": [{"path": T, "status": 404, "body": {}}], "calls": [["discourse_ai_list_custom_tools", {}], ["discourse_ai_get_custom_tool_guide", {"topic": "presets"}], ["resources/read", {"uri": "discourse://ai/custom-tools/authoring-guide"}], ["discourse_ai_get_custom_tool_guide", {"topic": "http"}]]},
]
json.dump(cases, open("cases_ai_tools.json", "w"))
