Command | UPDATE entries SET run_id=?5, seq=?6, status=?7, updated_at=?8
WHERE key=?1 AND version=?2 AND item_id=?3 AND seq=?4
  AND kind='user_message' AND parent_id IS NULL AND whole=1
