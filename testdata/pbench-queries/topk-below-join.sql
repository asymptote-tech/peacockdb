SELECT d_k, d_name, f_id, f_k FROM dim JOIN fact ON d_k = f_k WHERE d_id % 40 = 1 ORDER BY f_id LIMIT 10
