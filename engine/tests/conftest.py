import os
import sys
import tempfile
from pathlib import Path

# Deterministic, offline test configuration with an isolated data/models dir,
# so the suite never touches a real installation or the network.
_ROOT = Path(tempfile.mkdtemp(prefix="notevoice-engine-tests-"))
os.environ.setdefault("NOTEVOICE_ALLOW_MOCK", "1")
os.environ.setdefault("NOTEVOICE_ENGINE_TOKEN", "")
os.environ.setdefault("NOTEVOICE_SUMMARY_PROVIDER", "local")
os.environ.setdefault("NOTEVOICE_DATA_DIR", str(_ROOT / "data"))
os.environ.setdefault("NOTEVOICE_MODELS_DIR", str(_ROOT / "models"))
# Starlette's TestClient sends `Host: testserver`.
os.environ.setdefault("NOTEVOICE_ENGINE_ALLOWED_HOSTS", "testserver")
os.environ.setdefault("NOTEVOICE_HF_ENDPOINT", "http://127.0.0.1:9")  # unroutable: tests never download

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
