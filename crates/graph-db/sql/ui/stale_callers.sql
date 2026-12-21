SELECT issue_type, target_fqn_v1, target_fqn_v2, caller_fqn_to_fix, caller_file_path,
                    approx_call_line_v2, call_snippet_in_code, v1_edge_resolution_kind
             FROM audit_stale_callers($1, $2)
             WHERE notice IS NULL
             LIMIT $3
