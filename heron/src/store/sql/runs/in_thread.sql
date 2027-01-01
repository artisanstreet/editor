BodyRow | SELECT body FROM runs INDEXED BY runs_by_thread WHERE thread_id=?1 AND id=?2
