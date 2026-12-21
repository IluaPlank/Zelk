SELECT adapter_name, adapter_version, component_kind, grammar_version, hash_scheme, capabilities,
                    to_char(registered_at, 'YYYY-MM-DD HH24:MI')
             FROM adapter_manifests ORDER BY component_kind DESC, adapter_name, registered_at DESC
