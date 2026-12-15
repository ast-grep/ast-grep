import platform
from pathlib import Path

import pytest
from ast_grep_py import SgRoot, register_dynamic_language

source = """
{
  "test": 123
}
""".strip()


def test_load_json_lang():
    parser = {
        ('Darwin', 'arm64'): 'json-mac.so',
        ('Linux', 'x86_64'): 'json-linux.so',
        ('FreeBSD', 'amd64'): 'json-freebsd.so',
    }.get((platform.system(), platform.machine()))
    if not parser:
        pytest.skip('No JSON parser fixture for this platform')
    register_dynamic_language({
        "myjson": {
            "library_path": str(Path(__file__).resolve().parents[3] / 'fixtures' / parser),
            "language_symbol": "tree_sitter_json",
            "extensions": ["myjson"],
        }
    })
    sg = SgRoot(source, "myjson")
    root = sg.root()
    node = root.find(pattern="123")
    assert node
    assert node.kind() == "number"
    node = root.find(pattern="456")
    assert not node
