# Prints the markdown view with the time it ran.
printf '{"schema": 1, "kind": "markdown", "text": "# Notes\\n\\nUpdated at %s.\\n\\n- review **#158**\\n- ship layouts"}\n' "$(date +%H:%M:%S)"
