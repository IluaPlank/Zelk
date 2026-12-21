UPDATE index_jobs j SET status = 'failed', finished_at = now(), error_message = 'процесс индексации прерван'
             WHERE j.status = 'running'
               AND NOT EXISTS (SELECT 1 FROM pg_locks l
                               WHERE l.locktype = 'advisory' AND l.granted AND l.objsubid = 2
                                 AND l.classid = $1::int::oid AND l.objid = j.id::int::oid)