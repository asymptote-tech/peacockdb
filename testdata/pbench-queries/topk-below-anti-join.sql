SELECT f_id, f_k FROM fact WHERE NOT EXISTS (SELECT 1 FROM dim WHERE d_k = f_k AND d_id % 40 <> 1) ORDER BY f_id LIMIT 10
