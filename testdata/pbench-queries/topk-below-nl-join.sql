SELECT t_v, f_id, f_qty FROM (SELECT t_v FROM tiny WHERE t_id = 7) t JOIN fact ON f_qty > t_v ORDER BY f_id LIMIT 10
