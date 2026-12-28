# faicode Glossary

faicode is a terminal coding agent. This glossary fixes the vocabulary used across the specification, code, and documentation.

## Language

**Requirement (R#)**:
A numbered, testable statement of required behavior in `SPEC.md`.
_Avoid_: Task, ticket, item

**Workspace**:
The directory tree inside which path-based tools are permitted to operate.
_Avoid_: Project root, sandbox root, working directory

**Provider**:
A chat/completions backend that produces model responses for the agent.
_Avoid_: Backend, API, model server

**Profile**:
A named configuration preset that selects how to reach a provider, such as provider, model, endpoint, and credentials.
_Avoid_: Preset, environment, account

**Session**:
The saved conversation associated with a workspace, including model context, displayed log, and prompt history.
_Avoid_: Chat, history file, thread

**Headless run**:
A single non-interactive invocation that executes one prompt and reports the outcome as machine-readable output.
_Avoid_: CLI mode, batch mode, script mode

**Agent step**:
One iteration of the agent loop in which the model is called and its response is handled.
_Avoid_: Turn, round, iteration

**Argument retry**:
An additional attempt to execute a tool call whose arguments are malformed, up to a fixed limit, before an error result is returned.
_Avoid_: JSON retry, parse retry

**Tool**:
An operation the model can request during the agent loop.
_Avoid_: Function, command, action

**Tool call**:
A model's request to execute a Tool with a JSON argument payload.
_Avoid_: Function call, function, action

**Tool result**:
The output of executing a Tool call, returned to the model as the tool message that follows it.
_Avoid_: Tool output, tool response

**Reasoning**:
Model-generated text produced while working out an answer, distinct from the answer, tool calls, and their results. Shown to the user but not part of the conversation history.
_Avoid_: Thinking, thought, chain of thought, reasoning message

**Cancellation**:
A request to stop an in-progress operation and exit cleanly rather than panic or hang.
_Avoid_: Abort, kill, timeout
