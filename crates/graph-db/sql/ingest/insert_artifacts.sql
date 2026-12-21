INSERT INTO parse_artifacts (blob_id, file_format, adapter_name, grammar_version, parser_options_hash,
                                              parse_status, parse_error_msg, payload_format, payload, payload_size)
                 SELECT * FROM unnest($1::bigint[], $2::text[], $3::text[], $4::text[], $5::text[],
                                      $6::text[], $7::text[], $8::text[], $9::bytea[], $10::int[])
                 ON CONFLICT (blob_id, file_format, adapter_name, grammar_version, parser_options_hash) DO NOTHING