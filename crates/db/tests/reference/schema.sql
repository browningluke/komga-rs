select type || '|' || name || '|' || tbl_name || '|' || coalesce(sql, '-') from sqlite_master
    where name not like 'sqlite_stat%' order by type, name
