#!/bin/bash
# Breather · Codex hook
# This adapter never calls a model, reads a transcript, or prints instructions.
# Codex must explicitly trust the command before it can run.
exec 2>/dev/null

# Parse and validate bytes before any Bash substitution can remove NULs or
# trailing newlines. JSON::PP is part of the same system Perl used by the signer;
# this avoids macOS-version differences in plutil's raw string extraction.
set -o pipefail
METADATA=$(/usr/bin/head -c 1048577 \
  | /usr/bin/env -i PATH=/usr/bin:/bin /usr/bin/perl -MJSON::PP -e '
      use strict;
      use warnings;
      local $/;
      my $input = <STDIN>;
      defined($input) && length($input) <= 1048576 && index($input, "\0") < 0 or exit 1;
      my $payload = eval { JSON::PP->new->utf8->decode($input) };
      ref($payload) eq "HASH" or exit 1;
      sub identifier {
        # Encoding preserves the JSON string/number distinction. Only complete
        # ASCII string values may leave this parser; private fields never do.
        my $encoded = JSON::PP->new->utf8->allow_nonref->encode($_[0]);
        return $encoded =~ /\A"([A-Za-z0-9_.:-]{1,256})"\z/ ? $1 : undef;
      }
      my $event = identifier($payload->{hook_event_name});
      defined($event) && $event =~ /\A(?:UserPromptSubmit|Stop|Interrupt|SessionEnd)\z/ or exit 1;
      print "$event\n";
      my $session = identifier($payload->{session_id});
      defined($session) or exit 0;
      my $turn = $event eq "SessionEnd" ? "" : identifier($payload->{turn_id});
      defined($turn) or exit 0;
      print "$session\n$turn";
    ') || exit 0

EVENT=${METADATA%%$'\n'*}
# Codex expects JSON from Stop hooks on exit 0. An empty object is neutral:
# no context, request to block, or user-visible diagnostic is returned.
# Install the trap before validating other fields so all known Stop failures
# follow the same contract as successful delivery.
if [ "$EVENT" = "Stop" ]; then
  trap 'printf "{}\n"' EXIT
fi
[[ "$METADATA" == *$'\n'* ]] || exit 0
IDENTITY=${METADATA#*$'\n'}
SESSION_ID=${IDENTITY%%$'\n'*}
if [ "$EVENT" = "SessionEnd" ]; then
  TURN_ID=""
else
  [[ "$IDENTITY" == *$'\n'* ]] || exit 0
  TURN_ID=${IDENTITY#*$'\n'}
fi

# Only the fixed metadata fields enter the signer. The secret is read directly
# from a no-follow file descriptor and never appears in argv, stdout, or logs.
TOKEN_FILE="${0%/*}/auth-token"
SIGNED_REQUEST=$(printf '%s\0%s\0%s' "$EVENT" "$SESSION_ID" "$TURN_ID" \
  | /usr/bin/env -i PATH=/usr/bin:/bin \
    /usr/bin/perl -MDigest::SHA=sha256_hex,hmac_sha256_hex -MFcntl=:DEFAULT,:mode -e '
      use strict;
      use warnings;
      my $token_path = shift @ARGV;
      sysopen my $token_file, $token_path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK or exit 1;
      my @metadata = stat($token_file);
      @metadata && S_ISREG($metadata[2]) && ($metadata[2] & 07777) == 0600
        && $metadata[4] == $> && $metadata[7] == 65 or exit 1;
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
      my ($event, $session_id, $turn_id) = @fields;
      $event =~ /\A(?:UserPromptSubmit|Stop|Interrupt|SessionEnd)\z/ or exit 1;
      $session_id =~ /\A[A-Za-z0-9_.:-]{1,256}\z/ or exit 1;
      if ($event ne "SessionEnd") {
        $turn_id =~ /\A[A-Za-z0-9_.:-]{1,256}\z/ or exit 1;
      }

      my $source = substr(sha256_hex("breather-codex-session-v3\0$encoded_key\0$session_id"), 0, 32);
      my $turn = $event eq "SessionEnd" ? "" : substr(
        sha256_hex("breather-codex-turn-v3\0$encoded_key\0$session_id\0$turn_id"), 0, 32
      );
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
      my $turn_json = length($turn) ? qq{"$turn"} : "null";
      my $body = qq{{"v":3,"provider":"codex","event":"$event","source_id":"$source","turn_id":$turn_json,"sent_at":$sent_at,"nonce":"$nonce"}};
      my $message = join("\0", "breather-http-auth-v1", "POST", "/event", $body);
      print hmac_sha256_hex($message, $key), "\n", $body;
    ' "$TOKEN_FILE" 2>/dev/null) || exit 0

SIGNATURE=${SIGNED_REQUEST%%$'\n'*}
BODY=${SIGNED_REQUEST#*$'\n'}
[ "$BODY" != "$SIGNED_REQUEST" ] || exit 0
[[ "$SIGNATURE" =~ ^[0-9a-f]{64}$ ]] || exit 0
CURL_BIN=/usr/bin/curl

# Closed app, rejected event, and network failure remain non-blocking. Only
# Stop returns its neutral JSON object; no output adds conversation context.
printf '%s' "$BODY" \
  | "$CURL_BIN" -q --silent --noproxy '*' \
      --connect-timeout 0.25 --max-time 1 \
      --request POST http://127.0.0.1:17422/event \
      --header 'Content-Type: application/json' \
      --header "X-Breather-Signature: $SIGNATURE" \
      --data-binary @- --output /dev/null >/dev/null 2>/dev/null
exit 0
