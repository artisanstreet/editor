UPDATE entries SET version=version+1, activity='"tool"', bytes=0, lines=0, leaves=NULL, whole=1,
    entry='{"type":"error","kind":"execution","message":"projected elsewhere"}'
WHERE key%3<>0;
