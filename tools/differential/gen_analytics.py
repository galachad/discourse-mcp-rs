import json
CAT = {"reports": [{"type": "signups", "title": "Signups", "x": 1}, {"type": "posts", "plugin": None}, "junk"]}
cases = [
 {"name": "an_ok", "rules": [
   {"path": r"admin/reports\.json", "body": CAT},
   {"path": r"admin/reports/signups", "body": {"report": {"type": "signups", "data": [1]}}},
   {"path": r"admin/reports/posts", "body": {"type": "posts"}},
   {"path": "dashboard-support", "body": {"resolved": 1, "zz": [1]}},
   {"path": "summarization/t/5", "body": {"ai_topic_summary": {"summarized_text": "x" * 30, "algorithm": "m", "outdated": False}}},
   {"path": "summarization/t/6", "body": None},
   {"path": "semantic-search", "body": {"posts": [{"id": 1, "blurb": "b", "topic_id": 2, "accepted_answer": True}], "topics": [{"id": 2, "title": "T", "has_accepted_answer": False}], "users": [{"id": 1, "username": "a"}], "categories": [{"id": 1, "name": "c"}, {"id": 1}], "tags": ["x", {"id": 1, "name": "y"}], "term": "T", "more_full_page_results": True}},
   {"path": "sentiment/posts", "body": {"posts": [{"post_id": 1, "excerpt": "hello", "sentiment": "positive", "other": 1}], "has_more": True, "next_offset": 10}},
 ], "calls": [
   ["discourse_list_reports", {}],
   ["discourse_get_report", {"report_type": "signups", "start_date": "2026-01-01", "facets": ["a", "b"], "filters": {"z": 1, "2": [True, "x"], "a": "q"}, "limit": 5, "cache": True}],
   ["discourse_get_report", {"report_type": "posts"}],
   ["discourse_get_report", {"report_type": "nope"}],
   ["discourse_get_report", {"report_type": "Bad-Type"}],
   ["discourse_get_report", {"report_type": "posts", "start_date": "2026/01/01"}],
   ["discourse_get_support_dashboard", {"category_ids": [1, 2], "end_date": "2026-02-02"}],
   ["discourse_ai_get_topic_summary", {"topic_id": 5}], ["discourse_ai_get_topic_summary", {"topic_id": 6}],
   ["discourse_ai_semantic_search", {"query": "foo bar"}], ["discourse_ai_semantic_search", {"query": "x", "hyde": False}], ["discourse_ai_semantic_search", {"query": "x", "hyde": True}],
   ["discourse_ai_list_sentiment_posts", {"group_by": "tag", "group_value": "t", "limit": 3}],
   ["discourse_ai_list_sentiment_posts", {"group_by": "user", "group_value": ""}]]},
 {"name": "an_err", "rules": [{"path": r"admin/reports\.json", "status": 429, "body": {"errors": ["please wait 12 seconds"]}}, {"path": "(reports|dashboard|summarization|semantic|sentiment)", "status": 404, "body": {}}], "calls": [
   ["discourse_list_reports", {}], ["discourse_get_report", {"report_type": "x"}], ["discourse_get_support_dashboard", {}],
   ["discourse_ai_get_topic_summary", {"topic_id": 5}], ["discourse_ai_semantic_search", {"query": "x"}], ["discourse_ai_list_sentiment_posts", {"group_by": "tag", "group_value": "t"}]]},
 {"name": "an_403", "rules": [{"path": "(reports|dashboard|summarization|semantic|sentiment)", "status": 403, "body": {"errors": ["no"]}}], "calls": [["discourse_list_reports", {}], ["discourse_ai_semantic_search", {"query": "x"}]]},
 {"name": "an_none", "auth": "none", "rules": [], "calls": [["discourse_list_reports", {}], ["discourse_ai_list_sentiment_posts", {"group_by": "tag", "group_value": "t"}], ["discourse_get_support_dashboard", {}]]},
]
json.dump(cases, open("cases_analytics.json", "w"))
