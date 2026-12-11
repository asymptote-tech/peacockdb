SELECT f_id, f_k FROM fact WHERE f_k IN (SELECT d_k FROM dim WHERE d_id % 40 = 1) ORDER BY f_id LIMIT 10
