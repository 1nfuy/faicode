# Session keyed by workspace only

One saved session is stored per workspace and keyed only by the canonical workspace path, not by profile or model. We chose conversational continuity across provider/profile/model changes over separate contexts per configuration; when the active profile or model differs from the saved one, the TUI shows a notification instead of silently starting a new conversation.
