#!/usr/bin/env bash
# wait up to ~110s for new watcher lines; print them compactly
cd /Users/hengliu/workspace/devdesk/target/e2e
n=$(wc -l < logs/watch.log)
for i in $(seq 1 11); do sleep 10; m=$(wc -l < logs/watch.log); [ $m -gt $n ] && break; done
tail -n +$((n+1)) logs/watch.log | cut -c1-${1:-420}
