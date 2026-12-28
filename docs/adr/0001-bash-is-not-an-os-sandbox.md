# bash is not an OS sandbox

The workspace path guard applies to the dedicated path tools (`read`, `write`, `list`); the `bash` tool is a real shell whose working directory is the workspace, not an OS-level sandbox, so commands can still address absolute paths outside it. We chose portability and a simple, predictable shell experience over OS-specific isolation (chroot, containers, seccomp); users who need hard isolation should run faicode inside a container or VM.
