select installed_rank || '|' || version || '|' || description || '|' || type || '|' || script
    || '|' || coalesce(checksum, '-') || '|' || installed_by || '|' || success
    from flyway_schema_history order by installed_rank
