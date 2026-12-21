SELECT id, job_type, status, to_char(started_at, 'YYYY-MM-DD HH24:MI:SS'),
                    to_char(finished_at, 'YYYY-MM-DD HH24:MI:SS'), target_version_id, stats_json, error_message
             FROM index_jobs WHERE workspace_uid = $1 ORDER BY id DESC LIMIT $2
