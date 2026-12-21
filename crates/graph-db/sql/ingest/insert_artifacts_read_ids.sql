SELECT id, blob_id, file_format, adapter_name, grammar_version, parser_options_hash
                 FROM parse_artifacts WHERE blob_id = ANY($1)