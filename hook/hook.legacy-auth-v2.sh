#!/bin/bash
# Breather · Claude Code hook
#
# Claude sends more context than Breather needs. Keep the full payload inside
# this short-lived process, allow only the event and opaque IDs through, and
# hash those IDs with the installation secret before contacting the local app.

PAYLOAD=$(cat 2>/dev/null) || exit 0

extract_string() {
  printf '%s' "$PAYLOAD" \
    | /usr/bin/plutil -extract "$1" raw -expect string -n -o - - 2>/dev/null
}

EVENT=$(extract_string hook_event_name) || exit 0
case "$EVENT" in
  UserPromptSubmit|Stop) ;;
  *) exit 0 ;;
esac

warn_if_stop() {
  if [ "$EVENT" = "Stop" ]; then
    printf '%s\n' '{"systemMessage":"[Breather] This interaction could not be saved. Open Breather to check that it is running and able to save your history."}'
  fi
}

# Authentication stays in a private file next to the installed hook. Validate
# the file before reading it; a missing or unsafe credential fails open just
# like an unavailable app. The test override is never written to Claude's
# settings and is only used by the script's isolated regression tests.
TOKEN_FILE=${BREATHER_TEST_TOKEN_FILE:-"${0%/*}/auth-token"}
if [ -L "$TOKEN_FILE" ] || [ ! -f "$TOKEN_FILE" ] || [ ! -O "$TOKEN_FILE" ]; then
  warn_if_stop
  exit 0
fi
TOKEN_MODE=$(/usr/bin/stat -f '%Lp' "$TOKEN_FILE" 2>/dev/null) \
  || TOKEN_MODE=$(/usr/bin/stat -c '%a' "$TOKEN_FILE" 2>/dev/null) \
  || TOKEN_MODE=""
if [ "$TOKEN_MODE" != "600" ]; then
  warn_if_stop
  exit 0
fi
TOKEN=$(/bin/cat "$TOKEN_FILE" 2>/dev/null) || {
  warn_if_stop
  exit 0
}
if ! [[ "$TOKEN" =~ ^[0-9a-f]{64}$ ]]; then
  warn_if_stop
  exit 0
fi

SESSION_ID=$(extract_string session_id) || SESSION_ID=""
PROMPT_ID=$(extract_string prompt_id) || PROMPT_ID=""

SOURCE_ID=""
TURN_ID=""
if [ -n "$SESSION_ID" ]; then
  SOURCE_HASH=$(printf 'breather-session-v2\0%s\0%s' "$TOKEN" "$SESSION_ID" \
    | /usr/bin/shasum -a 256 2>/dev/null) || SOURCE_HASH=""
  SOURCE_HASH=${SOURCE_HASH%% *}
  SOURCE_ID=${SOURCE_HASH:0:32}

  if [ -n "$PROMPT_ID" ]; then
    TURN_HASH=$(printf 'breather-turn-v2\0%s\0%s\0%s' "$TOKEN" "$SESSION_ID" "$PROMPT_ID" \
      | /usr/bin/shasum -a 256 2>/dev/null) || TURN_HASH=""
    TURN_HASH=${TURN_HASH%% *}
    TURN_ID=${TURN_HASH:0:32}
  fi
fi

if [ -n "$SOURCE_ID" ]; then
  SOURCE_JSON="\"$SOURCE_ID\""
else
  SOURCE_JSON="null"
fi

if [ -n "$TURN_ID" ]; then
  TURN_JSON="\"$TURN_ID\""
else
  TURN_JSON="null"
fi

BODY="{\"v\":1,\"event\":\"$EVENT\",\"source_id\":$SOURCE_JSON,\"turn_id\":$TURN_JSON}"
CURL_BIN=${BREATHER_TEST_CURL_BIN:-/usr/bin/curl}

# Never delay or block Claude if Breather is closed or unavailable.
HTTP_STATUS=$(printf '%s' "$BODY" \
  | "$CURL_BIN" --silent \
      --connect-timeout 0.25 --max-time 1 \
      --request POST http://127.0.0.1:17422/event \
      --header 'Content-Type: application/json' \
      --header @<(printf 'X-Breather-Token: %s\n' "$TOKEN") \
      --data-binary @- --output /dev/null --write-out '%{http_code}' 2>/dev/null)
CURL_RESULT=$?

# Submit-hook stdout becomes Claude context, so it must always stay empty.
# Stop is a safe point to surface the existing local tracking warning.
if [ "$EVENT" = "Stop" ] && { [ "$CURL_RESULT" -ne 0 ] || [ "$HTTP_STATUS" != "200" ]; }; then
  warn_if_stop
fi

exit 0
