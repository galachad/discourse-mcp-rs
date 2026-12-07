import json
R1 = {"id": 7, "type": "ReviewableFlaggedPost", "status": 0, "priority": 5, "score": 3.5, "topic_id": 4, "target_created_by_id": 2,
      "topic": {"id": 4, "title": "T", "posters": [{"user_id": 1}]}, "payload": {"raw": "x" * 4100, "list": ["a", 1, None]}, "version": 2,
      "bundled_actions": ["b1"], "reviewable_score_ids": [11, 99], "editable_fields": [{"id": "category_id"}]}
ROOT = {"reviewables": [R1, {"id": 8, "status": "approved", "priority": 99, "available_actions": [{"id": "agree", "label": "Agree", "fields": ["note"]}], "history": [{"id": 1, "details": {"a": 1}}], "version": "x"}],
        "bundled_actions": [{"id": "b1", "actions": ["agree_and_keep", {"id": "disagree", "server_action": "disagree_srv", "require_reject_reason": True}, "agree_and_keep"]}],
        "actions": [{"id": "agree_and_keep", "label": "Keep", "additional_fields": [{"name": "reason"}, "extra", {"key": "k"}]}],
        "reviewable_scores": [{"id": 11, "reviewable_id": 7, "score": 1}], "reviewable_notes": [{"id": 3, "reviewable_id": 8, "note": "n"}],
        "users": [{"id": 1, "username": "a", "x": 1}], "topics": [{"id": 4, "title": "T"}], "categories": [{"id": 2, "name": "c", "slug": "c", "color": "fff"}],
        "meta": {"total_rows_reviewables": 25, "load_more_reviewables": "/review?offset=10"}}
cases = [
 {"name": "mod_count", "rules": [{"path": "review/count", "body": {"count": 4}}], "calls": [["discourse_get_review_queue_count", {}]]},
 {"name": "mod_count_num", "rules": [{"path": "review/count", "body": 9}], "calls": [["discourse_get_review_queue_count", {}]]},
 {"name": "mod_count_err", "rules": [{"path": "review/count", "status": 429, "body": {"errors": ["You must wait 12 seconds"]}}], "calls": [["discourse_get_review_queue_count", {}]]},
 {"name": "mod_list", "rules": [{"path": r"review\.json", "body": ROOT}], "calls": [
   ["discourse_list_reviewables", {}],
   ["discourse_list_reviewables", {"offset": 10, "status": "all", "type": " ALL ", "topic_id": 0, "category_id": 3, "priority": "high", "username": "", "flagged_by": "bob", "sort_order": "score"}],
   ["discourse_list_reviewables", {"from_date": "any", "to_date": "2024-01-01", "claimed_by": "x", "reviewed_by": "y", "score_type": "spam", "topic_id": 5}]]},
 {"name": "mod_list_hasmore", "rules": [{"path": r"review\.json", "body": {"reviewables": [], "meta": {"has_more": False, "total": 3}}}], "calls": [["discourse_list_reviewables", {}]]},
 {"name": "mod_list_err", "rules": [{"path": r"review\.json", "status": 400, "body": {}}], "calls": [["discourse_list_reviewables", {}]]},
 {"name": "mod_topics", "rules": [{"path": "review/topics", "body": {"reviewable_topics": [{"topic": {"id": 1, "title": "a", "claimed_by_id": 5}, "stats": {"count": 2, "unique_users": 1}}, {"id": 2, "title": "b", "flag_count": 3}]}}], "calls": [["discourse_list_reviewable_topics", {}]]},
 {"name": "mod_topics_arr", "rules": [{"path": "review/topics", "body": [{"id": 3}]}], "calls": [["discourse_list_reviewable_topics", {}]]},
 {"name": "mod_get", "rules": [{"path": "explain", "body": {"scores": [1]}}, {"path": r"review/7\.json", "body": dict(ROOT, reviewable=R1)}, {"path": r"review/8\.json", "body": ROOT}, {"path": r"review/9\.json", "status": 404, "body": {"error": "gone"}}], "calls": [
   ["discourse_get_reviewable", {"reviewable_id": 7}], ["discourse_get_reviewable", {"reviewable_id": 7, "include_explanation": True}], ["discourse_get_reviewable", {"reviewable_id": 8}], ["discourse_get_reviewable", {"reviewable_id": 9}]]},
 {"name": "mod_user", "rules": [{"path": "staff-info", "body": {"number_of_flags": 2, "number_of_deleted_posts": None}}], "calls": [["discourse_get_user_moderation_summary", {"username": "a b"}]]},
 {"name": "mod_user_err", "rules": [{"path": "staff-info", "status": 404, "body": {}}], "calls": [["discourse_get_user_moderation_summary", {"username": "ab"}]]},
 {"name": "mod_rev", "rules": [{"path": "revisions", "body": {"current_revision": 3, "edit_reason": "typo" * 10, "username": "u", "body_changes": {"inline": "<p>x</p>", "side_by_side": {"a": 1}, "n": 5, "b": True, "z": None}, "title_changes": "str", "tags_changes": {"previous": ["a", "b"], "current": []}, "wiki_changes": False}}], "calls": [
   ["discourse_get_post_revision", {"post_id": 5}], ["discourse_get_post_revision", {"post_id": 5, "revision": 2}]]},
 {"name": "mod_act", "rules": [{"method": "GET", "path": r"review/7\.json", "body": dict(ROOT, reviewable=R1)}, {"method": "GET", "path": r"review/8\.json", "body": dict(ROOT, reviewable=ROOT["reviewables"][1])},
    {"method": "PUT", "path": "perform/agree_and_keep", "body": {"reviewable_perform_result": {"success": "OK", "version": 3, "remove_reviewable_ids": [7], "reviewable_count": 1}}},
    {"method": "PUT", "path": "perform/disagree_srv", "body": {"reviewable": R1, "success": True}},
    {"method": "PUT", "path": "perform/", "status": 404, "body": {}}], "calls": [
   ["discourse_perform_reviewable_action", {"reviewable_id": 7, "action_id": " agree_and_keep ", "confirm": True}],
   ["discourse_perform_reviewable_action", {"reviewable_id": 7, "action_id": "agree_and_keep", "confirm": True, "expected_version": 1}],
   ["discourse_perform_reviewable_action", {"reviewable_id": 7, "action_id": "agree_and_keep", "confirm": True, "additional_fields": {"reason": "r", "bad": 1}}],
   ["discourse_perform_reviewable_action", {"reviewable_id": 7, "action_id": "disagree_srv", "confirm": True, "additional_fields": {"reject_reason": "no", "version": 9}}],
   ["discourse_perform_reviewable_action", {"reviewable_id": 7, "action_id": "nope", "confirm": True}],
   ["discourse_perform_reviewable_action", {"reviewable_id": 8, "action_id": "agree", "confirm": True}]]},
 {"name": "mod_act404", "rules": [{"method": "GET", "path": r"review/7\.json", "body": {"reviewable": {"id": 7, "version": 1, "available_actions": [{"id": "x"}]}}}, {"method": "PUT", "path": "perform/", "status": 404, "body": {}}], "calls": [
   ["discourse_perform_reviewable_action", {"reviewable_id": 7, "action_id": "x", "confirm": True}]]},
 {"name": "mod_noauth", "auth": "none", "rules": [], "calls": [["discourse_get_review_queue_count", {}], ["discourse_list_reviewables", {}], ["discourse_get_post_revision", {"post_id": 1}]]},
]
json.dump(cases, open("cases_moderation.json", "w"))
