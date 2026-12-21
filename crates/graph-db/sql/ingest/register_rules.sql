INSERT INTO resolution_rules (adapter_name, rule_code, rule_version, resolution_kind, confidence_model, description)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (adapter_name, rule_code, rule_version) DO NOTHING