import pytest
from pkg.calc import add


def test_add():
    assert add(1, 2) == 3


def test_add_fails():
    assert add(1, 2) == 4


@pytest.mark.parametrize("a,b,want", [(1, 1, 2), (2, 2, 5), ("x y", "z", "x yz")])
def test_params(a, b, want):
    assert add(a, b) == want


@pytest.mark.skip(reason="not now")
def test_skipped():
    pass


@pytest.mark.xfail
def test_expected_failure():
    assert False


class TestGroup:
    def test_method(self):
        assert add(2, 2) == 4

    def test_raises(self):
        raise ValueError("boom")


@pytest.fixture
def broken():
    raise RuntimeError("fixture broke")


def test_error_in_setup(broken):
    pass
