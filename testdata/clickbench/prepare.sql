COPY (SELECT * REPLACE (make_date("EventDate") AS "EventDate",
                        make_timestamp("EventTime" * 1000000) AS "EventTime")
      FROM read_parquet(@FILES@, binary_as_string = true))
TO '@OUT@' (FORMAT parquet);
