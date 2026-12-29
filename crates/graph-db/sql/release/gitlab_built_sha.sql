SELECT built_sha FROM gitlab_builds WHERE workspace_uid = $1 AND branch = $2
