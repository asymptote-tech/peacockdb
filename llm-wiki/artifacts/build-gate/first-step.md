# build-gate — the first step on a device

The five device cases on an L40S, tpcds sf1, cuDF 25.02. `test result: ok. 5 passed; 0 failed`
in 13.16 s.

This run used a test-only entry that replaced the probe load's mapping when its join's hold
lifted. The device cases of `tests::gpu_tests::prune_cases` use a `RunObserver` that prunes at
the join's `BuildDone`. They are the first four cases here, and q13 at `tp4-sized` in place of
the case with lane 0 empty. "The observer run" below records their run on the same device.

## What each case shows

- `planned`: the load's `partition_groups`.
- `given`: the mapping the case gave: the planned row groups that the build keys can reach, cut
  again over the same lanes.
- `read`: the row groups of each scan call that node timing recorded, lane by lane and batch by
  batch. These are the calls of the load.
- `rows`: the rows of each batch that the load emitted.
- The answer: the same as the unpruned device run's, by the answer rule, every cell exact.

## The cases

| case | planned | given = read | rows |
|---|---|---|---|
| q13 `tp1-single` | `[[[0..23]]]`, 24 groups | `[[[13,14,15,16,17]]]` | `[[614400]]` |
| q13 `tp4-single` | `[[[0..5]],[[6..11]],[[12..17]],[[18..23]]]` | `[[[13]],[[14]],[[15]],[[16,17]]]` | `[[122880],[122880],[122880],[245760]]` |
| q13 `tp4-single`, lane 0 empty | as q13 `tp4-single` | `[[],[[13,14]],[[15]],[[16,17]]]` | `[[],[245760],[122880],[245760]]` |
| q85 `tp1-single` | `[[[0,1,2,3,4,5]]]` | `[[[2,3]]]` | `[[245760]]` |
| q85 `tp4-single` | `[[[0]],[[1,2]],[[3]],[[4,5]]]` | `[[[2]],[[3]],[],[]]` | `[[122880],[122880],[],[]]` |

In each case `read` is equal to `given`.

## The answers

q13, all three cases:

```
+------+------------+------------+----------------------------------------+
| avg1 | avg2       | avg3       | sum(store_sales.ss_ext_wholesale_cost) |
+------+------------+------------+----------------------------------------+
| 7.75 | 516.342500 | 366.855000 | 1467.42                                |
+------+------------+------------+----------------------------------------+
```

q85, both cases:

```
+-------------------------------------------------+------+-------------+-------------------------+
| substr(reason.r_reason_desc,Int64(1),Int64(20)) | avg1 | avg2        | avg(web_returns.wr_fee) |
+-------------------------------------------------+------+-------------+-------------------------+
| Did not like the col                            | 94.0 | 3078.980000 | 92.970000               |
+-------------------------------------------------+------+-------------+-------------------------+
```

## The observer run

The five cases of `tests::gpu_tests::prune_cases` on the L40S, tpcds sf1, cuDF 25.02, on the
tree before the last fixes: the renames, the refusals and the guards.
`test result: ok. 5 passed; 0 failed` in 12.42 s. The pipeline's `gpu-tests` on the commit that
adds this record runs these five cases again.

- `executed`: the mapping the driver read after the observer's `ObserverDecision::Prune` at the
  join's `BuildDone`: the planned row groups that the build keys can reach, cut by
  `plan::batch_shape`.
- `read`, `rows` and the answer are as in the first run.

| case | planned | executed = read | rows |
|---|---|---|---|
| q13 `tp1-single` | `[[[0..23]]]`, 24 groups | `[[[13,14,15,16,17]]]` | `[[614400]]` |
| q13 `tp4-single` | `[[[0..5]],[[6..11]],[[12..17]],[[18..23]]]` | `[[[13]],[[14]],[[15]],[[16,17]]]` | `[[122880],[122880],[122880],[245760]]` |
| q13 `tp4-sized` | as q13 `tp4-single` | `[[],[],[[13,14,15,16,17]],[]]` | `[[],[],[614400],[]]` |
| q85 `tp1-single` | `[[[0,1,2,3,4,5]]]` | `[[[2,3]]]` | `[[245760]]` |
| q85 `tp4-single` | `[[[0]],[[1,2]],[[3]],[[4,5]]]` | `[[[2]],[[3]],[],[]]` | `[[122880],[122880],[],[]]` |

In each case `read` is equal to `executed`. q13 at `tp4-sized` reads lane 0 empty, and three
lanes in all.

The answers are the ones above: q13's in all three cases, and q85's in both.
