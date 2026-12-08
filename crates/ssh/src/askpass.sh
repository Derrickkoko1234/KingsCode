#!/bin/sh
# Return the prompt answer only on a successful broker response.
# OpenSSH marks confirmation prompts on versions that provide this hint.
if [ "${SSH_ASKPASS_PROMPT:-}" = confirm ]; then
  exit 1
fi
printf '%s' "$1" |
  curl -q -fs --noproxy '*' --max-time 125 --unix-socket "$KINGSCODE_ASKPASS_SOCKET" \
    --data-binary @- "http://localhost/$KINGSCODE_ASKPASS_SESSION"
