import json
AB = r"ai-agents"
IDX = {"ai_agents": [{"id": 1, "name": "A", "description": "d" * 200, "enabled": True, "user": {"id": 9}, "tools": [1, 2], "features": [{"id": 1, "module_name": "bot", "name": "B", "x": 1}], "extra": 1},
                     {"id": -1, "name": "S", "description": 5, "system": True}],
       "meta": {"tools": [{"id": "t", "name": "T", "native": True, "token_count": 3, "z": 1}, {"id": "u"}], "llms": [{"id": 1, "name": "L", "q": 1}], "mcp_servers": [{"id": 1}], "settings": {"s": 1}}}
FEAT = {"ai_features": [{"id": 1, "module_name": "bot"}, {"id": 2, "module_name": "spam"}, {"id": 3, "module_name": "bad name"}, {"id": 4, "module_name": "summarization"}]}
SETTINGS = {"site_settings": [{"setting": "ai_bot_enabled", "type": "bool", "value": "true"}, {"setting": "ai_bot_api_key", "type": "string", "value": ""}, {"setting": "ai_x", "type": "integer", "value": "5", "min": 1, "max": 10}, {"setting": "ai_list", "type": "list", "value": "a|b"}, {"setting": "secretive", "secret": True}]}
cases = [
 {"name": "ag_reads", "rules": [
   {"path": AB + r"\.json", "body": IDX}, {"path": AB + r"/5/edit", "body": {"ai_agent": {"id": 5}}},
   {"path": AB + r"/5/export", "body": {"agent": {"id": 5, "secret_bindings": [1]}, "tools": [{"a": 1, "secret_bindings": []}]}},
 ], "calls": [
   ["discourse_ai_list_agents", {}], ["discourse_ai_list_agents", {"view": "full"}], ["discourse_ai_list_agents", {"view": "x"}],
   ["discourse_ai_get_agent", {"id": 5}], ["discourse_ai_get_agent", {"id": "5"}], ["discourse_ai_get_agent", {"id": 0}], ["discourse_ai_get_agent", {"id": "0"}], ["discourse_ai_get_agent", {"id": "-3"}], ["discourse_ai_get_agent", {"id": 1.5}],
   ["discourse_ai_export_agent", {"id": 5}], ["discourse_ai_get_agent", {"id": 5, "x": 1}]]},
 {"name": "ag_writes", "rules": [
   {"method": "GET", "path": AB + r"/5/edit", "body": {"ai_agent": {"id": 5, "rag_uploads": [{"id": 3}, {"id": 4}], "mcp_server_tool_names": {"1": ["a"]}}}},
   {"method": "GET", "path": AB + r"/6/edit", "body": {"ai_agent": {"id": 6, "rag_uploads": [{"id": 0}]}}},
   {"method": "GET", "path": AB + r"/7/edit", "body": {"ai_agent": {"id": 7}}},
   {"method": "GET", "path": AB + r"/8/edit", "body": {}},
   {"method": "GET", "path": AB + r"/9/edit", "body": {"ai_agent": {"rag_uploads": [], "mcp_server_tool_names": []}}},
   {"path": ".*ai-agents.*", "body": {"ok": True}},
 ], "calls": [
   ["discourse_ai_create_agent", {"system_prompt": "p", "name": "N", "description": "D", "tools": ["a", ["b", {"x": 1}, True], ["c"]], "examples": [["a", "b"]], "top_p": 0.5, "subagent_ids": [-1, "3"]}],
   ["discourse_ai_create_agent", {"name": "N"}],
   ["discourse_ai_create_agent", {"name": "N", "description": "D", "system_prompt": "p", "subagent_ids": [0]}],
   ["discourse_ai_create_agent", {"name": "N", "description": "D", "system_prompt": "p", "subagent_ids": list(range(1, 23))}],
   ["discourse_ai_create_agent", {"name": "N", "description": "D", "system_prompt": "p", "bogus": 1}],
   ["discourse_ai_create_agent", {"name": "N", "description": "D", "system_prompt": "p", "thinking_effort": "huge", "compression_threshold": 5}],
   ["discourse_ai_update_agent", {"id": 5}],
   ["discourse_ai_update_agent", {"id": 5, "name": "X"}],
   ["discourse_ai_update_agent", {"id": 5, "mcp_server_ids": [1], "enabled": False}],
   ["discourse_ai_update_agent", {"id": 5, "rag_uploads": [], "mcp_server_ids": [1], "mcp_server_tool_names": {"b": [], "2": ["x"]}}],
   ["discourse_ai_update_agent", {"id": 5, "rag_uploads": []}],
   ["discourse_ai_update_agent", {"id": 6, "name": "X"}], ["discourse_ai_update_agent", {"id": 7, "name": "X"}], ["discourse_ai_update_agent", {"id": 8, "name": "X"}],
   ["discourse_ai_update_agent", {"id": 9, "rag_uploads": [], "mcp_server_ids": [2]}],
   ["discourse_ai_delete_agent", {"id": "5"}], ["discourse_ai_create_agent_user", {"id": -2}],
   ["discourse_ai_import_agent", {"bundle": {"agent": {"name": "a"}, "tools": []}}],
   ["discourse_ai_import_agent", {"bundle": {"persona": {"name": "a"}}, "force": True}],
   ["discourse_ai_import_agent", {"bundle": {"persona": {"name": "a"}}, "force": True, "confirm_force": True}],
   ["discourse_ai_import_agent", {"bundle": {"agent": []}}]]},
 {"name": "ag_err", "rules": [{"path": AB + r"\.json", "status": 422, "body": {"errors": ["bad", {"x": 1}]}}, {"path": AB + r"/1/", "status": 403, "body": {}}, {"path": AB + r"/2/", "status": 404, "body": {}}, {"path": AB + r"/3/", "status": 429, "body": {}}, {"path": AB + r"/4/", "status": 500, "body": {"error": "boom"}}, {"path": AB + r"/6/", "status": 502, "body": "x"}], "calls": [
   ["discourse_ai_list_agents", {}], ["discourse_ai_get_agent", {"id": 1}], ["discourse_ai_get_agent", {"id": 2}], ["discourse_ai_get_agent", {"id": 3}], ["discourse_ai_get_agent", {"id": 4}], ["discourse_ai_get_agent", {"id": 6}], ["discourse_ai_create_agent", {"name": "N", "description": "D", "system_prompt": "p"}]]},
 {"name": "ag_ro", "args": ["--toolsets", "all"], "rules": [], "calls": [["discourse_ai_delete_agent", {"id": 1}], ["discourse_ai_list_agents", {}]]},
 {"name": "ag_user", "auth": "user", "rules": [], "calls": [["discourse_ai_list_agents", {}], ["discourse_ai_delete_agent", {"id": 1}]]},
 {"name": "ft", "unordered_log": True, "rules": [
   {"method": "GET", "path": r"ai-features\.json", "body": FEAT},
   {"method": "GET", "path": r"ai-features/1/edit", "body": {"id": 1, "module_name": "bot", "features": []}},
   {"method": "GET", "path": r"ai-features/2/edit", "body": None},
   {"method": "GET", "path": r"ai-features/4/edit", "body": {"id": 4, "module_name": "summarization"}},
   {"method": "GET", "path": r"site_settings\.json\?filter_area=ai-features%2Fbot", "body": SETTINGS},
   {"method": "GET", "path": r"site_settings\.json", "body": {"site_settings": []}},
   {"method": "PUT", "path": "bulk_update", "body": {"success": "OK"}},
 ], "calls": [
   ["discourse_ai_list_features", {}],
   ["discourse_ai_get_feature_config", {"module_id": 1}], ["discourse_ai_get_feature_config", {"module_id": "2"}], ["discourse_ai_get_feature_config", {"module_id": 3}], ["discourse_ai_get_feature_config", {"module_id": 99}], ["discourse_ai_get_feature_config", {"module_id": 4}], ["discourse_ai_get_feature_config", {"module_id": "x"}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"ai_x": 7, "ai_list": ["a", "c"], "ai_bot_enabled": False}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"ai_x": 70}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"ai_bot_api_key": "s"}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"nope": "s"}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"ai_x": 3}, "original_values": {"ai_x": 5}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"ai_x": 3}, "original_values": {"ai_x": 6}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"ai_x": 3}, "original_values": {"ai_bot_enabled": True}}],
   ["discourse_ai_update_feature_config", {"module_id": 2, "settings": {"a": 1}}],
   ["discourse_ai_update_feature_config", {"module_id": 1, "settings": {"ai_x": {"o": 1}}}]]},
 {"name": "ft_list_arr", "rules": [{"path": r"ai-features\.json", "body": [{"id": 1}]}], "calls": [["discourse_ai_list_features", {}]]},
]
json.dump(cases, open("cases_ai.json", "w"))
