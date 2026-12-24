#!/bin/sh
# Opened in a terminal window by ish.app. Starts the installed ish.
cd "$HOME" || cd /
printf '\033]0;ish\007'
clear
for ish in /usr/local/bin/ish "$(command -v ish)" /opt/homebrew/bin/ish "$HOME/.cargo/bin/ish"; do
    [ -x "$ish" ] && exec "$ish"
done
echo "ish is not installed. Run the IntentShell installer, or put ish in /usr/local/bin."
exit 127
