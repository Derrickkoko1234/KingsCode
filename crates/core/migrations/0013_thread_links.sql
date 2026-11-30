-- Pull requests and issues linked to a thread, as JSON arrays in the UI's link shape
-- (ThreadPullRequestLink / ThreadIssueLink). NULL means none were ever linked.
ALTER TABLE threads ADD COLUMN pull_requests_json TEXT;
ALTER TABLE threads ADD COLUMN issues_json TEXT;
