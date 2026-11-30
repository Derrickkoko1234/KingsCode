-- Per-project presentation and folders: a chosen favicon file (relative to the project root),
-- an icon override (JSON: lucide, emoji or monogram), and the extra folders the project works
-- in (JSON array of {path, name}).
ALTER TABLE projects ADD COLUMN favicon_path TEXT;
ALTER TABLE projects ADD COLUMN project_icon_json TEXT;
ALTER TABLE projects ADD COLUMN tracked_folders_json TEXT;
