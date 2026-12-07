import json, hashlib
def h(name, tag_ids, parent, one, perms):
    c = {"name": name, "tag_ids": tag_ids, "parent_tag_id": parent, "one_per_topic": one, "permissions": [[g, 1 if a == "full" else 3] for g, a in sorted(perms)]}
    return hashlib.sha256(json.dumps(c, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()
TG = {"id": 5, "name": "Colors", "tags": [{"id": 1, "name": "red", "slug": "red", "count": 3}, {"id": 2, "name": "blue", "slug": "blue"}], "parent_tag": [{"id": 9, "name": "color", "slug": "color"}], "one_per_topic": False, "permissions": {"0": 1}}
H = h("Colors", [1, 2], 9, False, [(0, "full")])
TG2 = {"id": 6, "name": "alpha", "tags": [], "parent_tag": [], "one_per_topic": True, "permissions": {"10": 3, "0": 1}}
H2 = h("alpha", [], None, True, [(0, "full"), (10, "readonly")])
TAGS = {"tags": [{"id": 1, "text": "red"}, {"id": 2, "name": "blue"}, {"id": 3, "name": "green"}, {"id": 9, "name": "color"}]}
GROUPS = {"groups": [{"id": 10, "name": "g10"}], "total_rows_groups": 1}
Z = "0" * 64
base_rules = [{"method": "GET", "path": r"tag_groups/5\.json", "body": {"tag_group": TG}}, {"method": "GET", "path": r"tag_groups/6\.json", "body": {"tag_group": TG2}},
  {"method": "GET", "path": r"tag_groups\.json", "body": {"tag_groups": [TG, TG2]}}, {"method": "GET", "path": r"/tags\.json", "body": TAGS},
  {"method": "GET", "path": r"tag/77/info", "body": {"tag_info": {"id": 77, "name": "seventy"}}}, {"method": "GET", "path": r"tag/78/info", "status": 404, "body": {}},
  {"method": "GET", "path": r"groups\.json\?page=0", "body": GROUPS}, {"method": "GET", "path": r"groups\.json\?page=1", "body": {"groups": [], "total_rows_groups": 1}}]
cases = [
 {"name": "tg_search", "rules": [{"path": "filter/search", "body": {"results": [{"name": "Colors", "tags": [{"id": 1, "name": "red", "slug": "red", "x": 1}]}]}}], "calls": [
   ["discourse_search_tag_groups", {}], ["discourse_search_tag_groups", {"q": "  co ", "names": [" A", "b"], "limit": 1}], ["discourse_search_tag_groups", {"names": ["a", "A"]}], ["discourse_search_tag_groups", {"q": "   "}]]},
 {"name": "tg_search_bad", "rules": [{"path": "filter/search", "body": {"results": [{"name": "C", "tags": [{"id": 0, "name": "", "slug": "s"}]}]}}], "calls": [["discourse_search_tag_groups", {}]]},
 {"name": "tg_search_bad2", "rules": [{"path": "filter/search", "body": {"nope": 1}}], "calls": [["discourse_search_tag_groups", {}]]},
 {"name": "tg_list", "rules": base_rules, "calls": [["discourse_list_tag_groups", {}], ["discourse_get_tag_group", {"id": 5}], ["discourse_get_tag_group", {"id": 6}]]},
 {"name": "tg_list_bad", "rules": [{"path": "tag_groups", "body": {"tag_groups": [{"id": 1, "name": "x", "tags": [], "permissions": {"0": 1}}], "tag_group": {"id": 1, "name": "x", "tags": [], "permissions": {"0": 2}}}}], "calls": [["discourse_list_tag_groups", {}], ["discourse_get_tag_group", {"id": 1}]]},
 {"name": "tg_get_err", "rules": [{"path": "tag_groups", "status": 403, "body": {}}], "calls": [["discourse_get_tag_group", {"id": 1}], ["discourse_list_tag_groups", {}]]},
 {"name": "tg_create", "rules": base_rules + [{"method": "POST", "path": r"tag_groups\.json", "body": {"tag_group": dict(TG, id=11, name="New")}}], "calls": [
   ["discourse_create_tag_group", {"name": " colors ", "tags": [{"id": 1}], "permissions": [{"group_id": 0, "access": "full"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"name": " RED "}, {"id": 77}], "parent_tag": "  ", "permissions": [{"group_id": 0, "access": "full"}, {"group_id": 10, "access": "readonly"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"name": "brandnew"}], "permissions": [{"group_id": 0, "access": "full"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"name": "brandnew"}], "allow_tag_creation": True, "parent_tag": {"id": 3}, "one_per_topic": True, "permissions": [{"group_id": 0, "access": "full"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"id": 3}], "parent_tag": {"name": "green"}, "permissions": [{"group_id": 0, "access": "full"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"id": 78}], "permissions": [{"group_id": 0, "access": "full"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"id": 1}, {"name": "red"}], "permissions": [{"group_id": 0, "access": "full"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"id": 1}], "permissions": [{"group_id": 99, "access": "full"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"id": 1}], "permissions": [{"group_id": 1, "access": "full"}, {"group_id": 1, "access": "readonly"}]}],
   ["discourse_create_tag_group", {"name": "New", "tags": [{"id": "x"}], "permissions": []}]]},
 {"name": "tg_create_500", "rules": base_rules + [{"method": "POST", "path": r"tag_groups\.json", "status": 500, "body": {}}], "calls": [["discourse_create_tag_group", {"name": "N", "tags": [{"id": 1}], "permissions": [{"group_id": 0, "access": "full"}]}]]},
 {"name": "tg_create_422", "rules": base_rules + [{"method": "POST", "path": r"tag_groups\.json", "status": 422, "body": {"errors": ["x"]}}], "calls": [["discourse_create_tag_group", {"name": "N", "tags": [{"id": 1}], "permissions": [{"group_id": 0, "access": "full"}]}]]},
 {"name": "tg_create_badack", "rules": base_rules + [{"method": "POST", "path": r"tag_groups\.json", "body": {"tag_group": {"id": 3}}}], "calls": [["discourse_create_tag_group", {"name": "N", "tags": [{"id": 1}], "permissions": [{"group_id": 0, "access": "full"}]}]]},
 {"name": "tg_update", "rules": base_rules + [{"method": "PUT", "path": r"tag_groups/", "body": {"success": "OK", "tag_group": TG2}}], "calls": [
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": Z}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": Z, "name": "x"}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": H, "name": "ALPHA"}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": H, "name": "Colors"}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": H, "tags": [{"id": 1}]}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": H, "tags": [{"id": 1}], "confirm_tag_removal": True, "parent_tag": None}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": H, "parent_tag": None, "confirm_parent_removal": True}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": H, "one_per_topic": True}],
   ["discourse_update_tag_group", {"id": 5, "expected_state_hash": H, "one_per_topic": True, "acknowledge_possible_synthetic_permission_materialization": True}],
   ["discourse_update_tag_group", {"id": 6, "expected_state_hash": H2, "permissions": [{"group_id": 0, "access": "full"}]}],
   ["discourse_update_tag_group", {"id": 6, "expected_state_hash": H2, "permissions": [{"group_id": 0, "access": "full"}], "confirm_permission_replacement": True, "tags": [{"id": 3}]}],
   ["discourse_update_tag_group", {"id": 6, "expected_state_hash": H2, "tags": [{"id": 3}], "parent_tag": {"id": 3}}]]},
 {"name": "tg_update_badack", "rules": base_rules + [{"method": "PUT", "path": r"tag_groups/", "body": {"success": "nope"}}], "calls": [["discourse_update_tag_group", {"id": 6, "expected_state_hash": H2, "one_per_topic": False}]]},
 {"name": "tg_delete", "rules": base_rules[:2] + [{"method": "DELETE", "path": r"tag_groups/5", "body": {"success": "OK"}}, {"method": "DELETE", "path": r"tag_groups/6", "status": 403, "body": {}}], "calls": [
   ["discourse_delete_tag_group", {"id": 5, "name": "colors", "expected_state_hash": H, "confirm_delete": True, "acknowledge_category_relationship_removal": True, "acknowledge_unresolved_plugin_dependencies": True}],
   ["discourse_delete_tag_group", {"id": 5, "name": "Colors", "expected_state_hash": Z, "confirm_delete": True, "acknowledge_category_relationship_removal": True, "acknowledge_unresolved_plugin_dependencies": True}],
   ["discourse_delete_tag_group", {"id": 5, "name": "Colors", "expected_state_hash": H, "confirm_delete": True, "acknowledge_category_relationship_removal": True, "acknowledge_unresolved_plugin_dependencies": True}],
   ["discourse_delete_tag_group", {"id": 6, "name": "alpha", "expected_state_hash": H2, "confirm_delete": True, "acknowledge_category_relationship_removal": True, "acknowledge_unresolved_plugin_dependencies": True}]]},
 {"name": "tg_delete_ok", "rules": [{"method": "GET", "path": r"tag_groups/5\.json", "body": {"tag_group": TG}, "once": True}, {"method": "GET", "path": r"tag_groups/5\.json", "status": 404, "body": {}}, {"method": "DELETE", "path": r"tag_groups/5", "body": {"success": "OK"}}], "calls": [
   ["discourse_delete_tag_group", {"id": 5, "name": "Colors", "expected_state_hash": H, "confirm_delete": True, "acknowledge_category_relationship_removal": True, "acknowledge_unresolved_plugin_dependencies": True}]]},
 {"name": "tg_user", "auth": "user", "rules": [{"path": ".", "body": {}}], "calls": [["discourse_list_tag_groups", {}], ["discourse_create_tag_group", {"name": "N", "tags": [{"id": 1}], "permissions": [{"group_id": 0, "access": "full"}]}]]},
]
json.dump(cases, open("cases_tag_groups.json", "w"))
