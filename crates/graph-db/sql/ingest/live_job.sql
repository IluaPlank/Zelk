SELECT j.id FROM index_jobs j
             WHERE j.workspace_uid = $1 AND j.status = 'running'
               AND EXISTS (SELECT 1 FROM pg_locks l
                           WHERE l.locktype = 'advisory' AND l.granted AND l.objsubid = 2
                             AND l.classid = $2::int::oid AND l.objid = j.id::int::oid)
             ORDER BY j.id DESC LIMIT 1