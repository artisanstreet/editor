from contextlib import suppress
import ntpath
import posixpath
import shlex


def command(text, cwd, workdir=None):
    if not isinstance(text, str) or len(text.splitlines()) != 1:
        return None
    if workdir is not None and (not isinstance(workdir, str) or not workdir):
        return None
    paths = ntpath if ntpath.splitdrive(cwd)[0] else posixpath
    directory = paths.join(cwd, workdir or "")
    with suppress(ValueError):
        lexer = shlex.shlex(text, posix=True, punctuation_chars=";&|")
        lexer.whitespace_split = True
        lexer.commenters = ""
        if paths == ntpath:
            lexer.escape = ""
        args = list(lexer)
        if len(args) >= 4 and args[0] == "cd" and args[2] == "&&":
            directory = paths.join(directory, args[1])
            args = args[3:]
        if args[:1] == ["env"]:
            args = args[1:]
        if args[:2] == ["git", "-C"] and len(args) > 3:
            directory = paths.join(directory, args[2])
            args = ["git", *args[3:]]
        if paths == ntpath:
            args = [arg.replace("\\", "/") for arg in args]
        if args:
            return paths.normcase(paths.normpath(directory)), args
    return None


def grade(expect, action, cwd):
    if action.get("name") != expect["name"]:
        return f"expected {expect['name']}, got {action.get('name', 'a reply')}"
    args = action["arguments"]
    if action["name"] == "exec_command":
        actual = command(args.get("cmd"), cwd, args.get("workdir"))
        allowed = [command(candidate, expect.get("cwd", cwd)) for candidate in expect["commands"]]
        if not actual or actual not in allowed:
            return "wrong command or working directory"
    for key, value in expect.get("args", {}).items():
        if args.get(key) != value:
            return f"wrong {key}"
    return None
