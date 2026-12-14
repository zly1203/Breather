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

# The long-lived signing secret stays in a private file next to the installed
# hook. This shell never reads it: the short-lived Perl helper opens the file
# directly and emits only an anonymous payload plus a one-request HMAC proof.
TOKEN_FILE="${0%/*}/auth-token"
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

SESSION_ID=$(extract_string session_id) || SESSION_ID=""
PROMPT_ID=$(extract_string prompt_id) || PROMPT_ID=""

# Raw Claude identifiers enter the helper only through stdin. The helper reads
# the secret directly from its 0600 file, derives installation-scoped opaque
# IDs, creates a fresh nonce, and signs the exact bytes that curl will send.
SIGNED_REQUEST=$(printf '%s\0%s\0%s' "$EVENT" "$SESSION_ID" "$PROMPT_ID" \
  | /usr/bin/env -i PATH=/usr/bin:/bin \
    /usr/bin/perl -MDigest::SHA=sha256_hex,hmac_sha256_hex -e '
      use strict;
      use warnings;

      my $token_path = shift @ARGV;
      open my $token_file, "<", $token_path or exit 1;
      binmode $token_file;
      local $/;
      my $encoded_key = <$token_file>;
      close $token_file or exit 1;
      $encoded_key =~ /\A([0-9a-f]{64})\n\z/ or exit 1;
      $encoded_key = $1;
      my $key = pack("H*", $encoded_key);

      binmode STDIN;
      my $input = <STDIN>;
      defined $input or exit 1;
      my @fields = split(/\0/, $input, -1);
      @fields == 3 or exit 1;
      my ($event, $session_id, $prompt_id) = @fields;
      ($event eq "UserPromptSubmit" || $event eq "Stop") or exit 1;

      my ($source_id, $turn_id) = ("", "");
      if (length $session_id) {
        $source_id = substr(
          sha256_hex("breather-session-v2\0$encoded_key\0$session_id"), 0, 32
        );
        if (length $prompt_id) {
          $turn_id = substr(
            sha256_hex("breather-turn-v2\0$encoded_key\0$session_id\0$prompt_id"),
            0,
            32
          );
        }
      }

      open my $random, "<", "/dev/urandom" or exit 1;
      binmode $random;
      my $random_bytes = "";
      while (length($random_bytes) < 16) {
        my $read = sysread($random, $random_bytes, 16 - length($random_bytes), length($random_bytes));
        defined($read) && $read > 0 or exit 1;
      }
      close $random or exit 1;
      my $nonce = unpack("H*", $random_bytes);
      my $sent_at = time;
      my $source_json = length($source_id) ? qq{"$source_id"} : "null";
      my $turn_json = length($turn_id) ? qq{"$turn_id"} : "null";
      my $body = qq{{"v":2,"event":"$event","source_id":$source_json,"turn_id":$turn_json,"sent_at":$sent_at,"nonce":"$nonce"}};
      my $message = join("\0", "breather-http-auth-v1", "POST", "/event", $body);
      my $signature = hmac_sha256_hex($message, $key);
      print "$signature\n$body";
    ' "$TOKEN_FILE" 2>/dev/null) || {
      warn_if_stop
      exit 0
    }

SIGNATURE=${SIGNED_REQUEST%%$'\n'*}
BODY=${SIGNED_REQUEST#*$'\n'}
if [ "$BODY" = "$SIGNED_REQUEST" ] || ! [[ "$SIGNATURE" =~ ^[0-9a-f]{64}$ ]]; then
  warn_if_stop
  exit 0
fi
CURL_BIN=/usr/bin/curl

# Never delay or block Claude if Breather is closed or unavailable.
HTTP_STATUS=$(printf '%s' "$BODY" \
  | "$CURL_BIN" -q --silent \
      --noproxy '*' \
      --connect-timeout 0.25 --max-time 1 \
      --request POST http://127.0.0.1:17422/event \
      --header 'Content-Type: application/json' \
      --header "X-Breather-Signature: $SIGNATURE" \
      --data-binary @- --output /dev/null --write-out '%{http_code}' 2>/dev/null)
CURL_RESULT=$?

# Submit-hook stdout becomes Claude context, so it must always stay empty.
# Stop is a safe point to surface the existing local tracking warning.
if [ "$EVENT" = "Stop" ] && { [ "$CURL_RESULT" -ne 0 ] || [ "$HTTP_STATUS" != "200" ]; }; then
  warn_if_stop
fi

exit 0
