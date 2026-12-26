import pytest


@pytest.fixture(autouse=True)
def no_real_settings_folder(monkeypatch):
    """`apply` and `edit` take KONTOR_CONFIG_DIR: a test must never reach the folder of the person who runs it."""
    monkeypatch.delenv("KONTOR_CONFIG_DIR", raising=False)
