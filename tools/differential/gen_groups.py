import json
G = {"groups": [{"name": "staff", "id": 3, "automatic": True, "x": 1}, {"id": 41, "name": "devs", "user_count": 5}], "total_rows_groups": 2, "load_more_groups": "/groups?page=1", "extras": {"type_filters": ["my"]}}
cases = [
 {"name": "gr_list_all", "rules": [{"path": r"groups\.json\?page=0", "body": G}, {"path": r"groups\.json\?page=1", "body": {"groups": [], "total_rows_groups": 2, "load_more_groups": None}}], "calls": [["discourse_list_groups", {}]]},
 {"name": "gr_list_all_bad", "rules": [{"path": r"groups\.json", "body": {"groups": [{"id": -1, "name": "x"}]}}], "calls": [["discourse_list_groups", {}]]},
 {"name": "gr_list_page", "rules": [{"path": r"groups\.json", "body": G}], "calls": [
   ["discourse_list_groups", {"page": 0}], ["discourse_list_groups", {"filter": "  dev ", "asc": False, "order": "name", "type": "public", "username": " bob "}],
   ["discourse_list_groups", {"filter": "   "}], ["discourse_list_groups", {"page": 3, "username": ""}]]},
 {"name": "gr_list_page_nototal", "rules": [{"path": r"groups\.json", "body": {"groups": [{"id": 1, "name": "a"}], "load_more_groups": "x", "total_rows_groups": -1}}], "calls": [["discourse_list_groups", {"page": 1}]]},
 {"name": "gr_list_page_bad", "rules": [{"path": r"groups\.json", "body": {"groups": [{"id": 1}]}}], "calls": [["discourse_list_groups", {"page": 1}]]},
 {"name": "gr_list_err", "rules": [{"path": r"groups\.json", "status": 404, "body": {}}], "calls": [["discourse_list_groups", {"page": 1}], ["discourse_list_groups", {}]]},
 {"name": "gr_get", "rules": [{"path": "by-id/9", "status": 403, "body": {"errors": ["nope", None, 3]}}, {"path": "groups/", "body": {"group": {"id": 1}}}], "calls": [
   ["discourse_get_group", {"id": 1}], ["discourse_get_group", {"name": " my group "}], ["discourse_get_group", {}], ["discourse_get_group", {"id": 1, "name": "x"}],
   ["discourse_get_group", {"id": 9}], ["discourse_get_group", {"name": "  ", "id": 2}], ["discourse_get_group", {"name": "a", "junk": 1}]]},
 {"name": "gr_create", "rules": [{"method": "POST", "path": "admin/groups", "body": {"basic_group": {"id": 5}}}], "calls": [
   ["discourse_create_group", {"usernames": [" a ", "b"], "plugin_fields": {"title": "over", "zz": 1, "2": "n"}, "title": None, "name": " grp ", "owner_usernames": ["o"], "visibility_level": 2, "custom_fields": {"k": "v"}, "junk": 1}],
   ["discourse_create_group", {"name": "g"}]]},
 {"name": "gr_create_fail", "rules": [{"method": "POST", "path": "admin/groups", "status": 422, "body": {"errors": ["Name taken"]}}], "calls": [["discourse_create_group", {"name": "g"}]]},
 {"name": "gr_create_429", "rules": [{"method": "POST", "path": "admin/groups", "status": 429, "body": {}}], "calls": [["discourse_create_group", {"name": "g"}]]},
 {"name": "gr_update", "rules": [{"method": "PUT", "path": "groups/", "body": {"success": "OK"}}], "calls": [
   ["discourse_update_group", {"id": 5}], ["discourse_update_group", {"id": 5, "plugin_fields": {}}],
   ["discourse_update_group", {"id": 5, "smtp_port": None, "update_existing_users": True, "name": " n ", "muted_tags": ["a"], "plugin_fields": {"x": 1}}]]},
 {"name": "gr_update_fail", "rules": [{"method": "PUT", "path": "groups/", "status": 400, "body": {"error": "bad thing"}}], "calls": [["discourse_update_group", {"id": 5, "title": "t"}]]},
 {"name": "gr_delete", "rules": [{"method": "DELETE", "path": "admin/groups/5", "body": {"success": "OK"}}, {"method": "DELETE", "path": "admin/groups/6", "status": 500, "body": {"failed": "FAILED"}}], "calls": [
   ["discourse_delete_group", {"id": 5}], ["discourse_delete_group", {"id": 6}]]},
 {"name": "gr_members", "rules": [{"path": "members.json", "body": {"members": [], "owners": [], "meta": {"total": 0}}}], "calls": [
   ["discourse_list_group_members", {"name": " my grp ", "limit": 5, "asc": True, "filter": " a "}], ["discourse_list_group_members", {"name": "g", "filter": ""}],
   ["discourse_list_group_membership_requests", {"name": "g", "order": "requested_at", "offset": 0}], ["discourse_list_group_membership_requests", {"name": "g", "filter": " "}]]},
 {"name": "gr_mut", "rules": [{"path": "members.json|owners.json", "body": {"success": "OK", "usernames": ["a"]}}], "calls": [
   ["discourse_add_group_members_by_username", {"id": 3, "usernames": [" a ", "b"], "notify_users": True}],
   ["discourse_add_group_members_by_user_id", {"id": 3, "user_ids": [1, 2]}],
   ["discourse_add_group_members_by_email", {"id": 3, "user_emails": [" a@b.co "]}],
   ["discourse_remove_group_members_by_username", {"id": 3, "usernames": ["a"]}],
   ["discourse_remove_group_members_by_user_id", {"id": 3, "user_ids": [7]}],
   ["discourse_remove_group_members_by_email", {"id": 3, "user_emails": ["x@y.z"]}],
   ["discourse_add_group_owners_by_username", {"id": 3, "usernames": ["a"], "notify_users": False}],
   ["discourse_add_group_owners_by_user_id", {"id": 3, "user_ids": [1]}],
   ["discourse_add_group_owners_by_email", {"id": 3, "user_emails": ["q@w.e"]}],
   ["discourse_remove_group_owners_by_username", {"id": 3, "usernames": ["a"]}],
   ["discourse_remove_group_owners_by_user_id", {"id": 3, "user_ids": [1]}],
   ["discourse_remove_group_owners_by_email", {"id": 3, "user_emails": ["q@w.e"]}],
   ["discourse_invite_group_members_by_email", {"id": 3, "emails": [" n@x.io"], "skip_email": True}],
   ["discourse_add_group_members_by_username", {"id": 3, "usernames": []}],
   ["discourse_add_group_members_by_email", {"id": 3, "user_emails": ["nope"]}]]},
 {"name": "gr_mut_err", "rules": [{"path": "members.json|owners.json", "status": 404, "body": {}}], "calls": [
   ["discourse_remove_group_owners_by_email", {"id": 3, "user_emails": ["q@w.e"]}], ["discourse_add_group_members_by_user_id", {"id": 3, "user_ids": [1]}]]},
 {"name": "gr_requests", "rules": [{"path": "handle_membership|request_membership|join|leave", "body": {"success": "OK"}}], "calls": [
   ["discourse_handle_group_membership_request", {"id": 1, "user_id": 2, "action": "approve"}],
   ["discourse_handle_group_membership_request", {"id": 1, "user_id": 2, "action": "deny"}],
   ["discourse_request_group_membership", {"name": " a b ", "reason": "  pls "}],
   ["discourse_join_group", {"id": 4}], ["discourse_leave_group", {"id": 4}]]},
 {"name": "gr_posts", "rules": [{"path": "posts.json", "body": {"posts": [{"id": 1, "cooked": "<p>hi</p>", "raw": "hi", "topic_id": 2, "username": "a"}, {"id": 9}], "categories": [{"id": 1, "name": "c"}, None]}}], "calls": [
   ["discourse_list_group_posts", {"group_name": "my grp"}], ["discourse_list_group_posts", {"group_name": "g", "before_post_id": 4, "category_id": 2}],
   ["discourse_list_group_posts", {"group_name": "g", "before": "2024-01-01T00:00:00Z"}], ["discourse_list_group_posts", {"group_name": "g", "before": "2024-01-01T00:00:00Z", "before_post_id": 1}]]},
 {"name": "gr_posts_err", "rules": [{"path": "posts.json", "status": 404, "body": {}}], "calls": [["discourse_list_group_posts", {"group_name": "g"}]]},
 {"name": "gr_noauth", "auth": "none", "rules": [{"path": "members.json", "body": {}}], "calls": [["discourse_list_group_membership_requests", {"name": "g"}], ["discourse_create_group", {"name": "g"}], ["discourse_join_group", {"id": 1}]]},
 {"name": "gr_user", "auth": "user", "rules": [{"path": ".", "body": {}}], "calls": [["discourse_create_group", {"name": "g"}], ["discourse_delete_group", {"id": 1}], ["discourse_update_group", {"id": 1, "title": "x"}]]},
]
json.dump(cases, open("cases_groups.json", "w"))
