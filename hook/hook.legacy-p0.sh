#!/bin/bash
# Breather. Claude Code hook.
# Sends a lightweight HTTP POST to the Breather app on each conversation turn (Stop event).

# Claude's Stop payload includes local project and transcript paths. Breather
# only needs a wake-up signal, so consume the payload without forwarding it.
cat >/dev/null
RESPONSE=$(curl -s -o /dev/null -w "%{http_code}" -m 1 -X POST http://127.0.0.1:17422/event \
  -H "Content-Type: application/json" \
  -d '{"hook_event_name":"Stop"}' 2>/dev/null)

if [ "$RESPONSE" != "200" ]; then
  echo '{"systemMessage": "[Breather] This interaction could not be saved. Open Breather to check that it is running and able to save your history."}'
fi

exit 0
