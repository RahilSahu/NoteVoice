"""Background model downloads: resumable, verified, cancellable.

* Every file is written to ``<name>.part`` and resumed with an HTTP ``Range``
  request after a dropped connection or a restart.
* A file only becomes visible under its real name after its size and hash
  match: SHA-256 (pinned in the catalogue or taken from the Hub's LFS record),
  the Piper voice list's MD5, or the git blob id for small non-LFS files.
* Archives (llama.cpp runtimes) are unpacked with path-traversal and link
  protection, then removed.
* Credentials (an optional Hugging Face token) are sent only to the Hub host
  and are dropped on any redirect to another host.
"""

from __future__ import annotations

import fnmatch
import json
import logging
import shutil
import stat
import tarfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import zipfile
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path

from . import catalog, policy, store
from .catalog import HF, ModelEntry

logger = logging.getLogger("notevoice.hub")

USER_AGENT = "NoteVoice/0.3 (model-hub; +https://github.com/notevoice)"
CHUNK = 1024 * 1024
RETRIES = 4
DISK_MARGIN = 256 * 1024 * 1024


class DownloadError(RuntimeError):
    pass


class Cancelled(Exception):
    pass


@dataclass
class PlannedFile:
    url: str
    path: str  # relative to the models dir
    size: int = 0
    sha256: str = ""
    md5: str = ""
    git_sha1: str = ""
    extract: str = ""


@dataclass
class Job:
    model_id: str
    id: str = field(default_factory=lambda: uuid.uuid4().hex[:12])
    state: str = "queued"  # queued | running | verifying | done | failed | cancelled
    bytes_done: int = 0
    bytes_total: int = 0
    files_done: int = 0
    files_total: int = 0
    current: str = ""
    speed_bps: float = 0.0
    error: str = ""
    created_at: float = field(default_factory=time.time)
    started_at: float = 0.0
    finished_at: float = 0.0
    cancel_event: threading.Event = field(default_factory=threading.Event, repr=False)

    def public(self) -> dict:
        remaining = max(0, self.bytes_total - self.bytes_done)
        eta = int(remaining / self.speed_bps) if self.speed_bps > 1 and self.state == "running" else None
        percent = round(100.0 * self.bytes_done / self.bytes_total, 1) if self.bytes_total else 0.0
        return {
            "id": self.id,
            "model_id": self.model_id,
            "state": self.state,
            "bytes_done": self.bytes_done,
            "bytes_total": self.bytes_total,
            "percent": percent,
            "files_done": self.files_done,
            "files_total": self.files_total,
            "current": self.current,
            "speed_bps": int(self.speed_bps),
            "eta_seconds": eta,
            "error": self.error,
            "created_at": int(self.created_at),
            "started_at": int(self.started_at) if self.started_at else None,
            "finished_at": int(self.finished_at) if self.finished_at else None,
        }


class _SameHostAuthRedirect(urllib.request.HTTPRedirectHandler):
    """Drop credentials when a redirect leaves the host they were meant for."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: D401
        new = super().redirect_request(req, fp, code, msg, headers, newurl)
        if new is not None:
            old_host = urllib.parse.urlsplit(req.full_url).hostname
            new_host = urllib.parse.urlsplit(newurl).hostname
            if old_host != new_host:
                for header in ("Authorization", "authorization"):
                    new.headers.pop(header, None)
                    new.unredirected_hdrs.pop(header, None)
        return new


_opener = urllib.request.build_opener(_SameHostAuthRedirect())


def _request(url: str, *, start: int = 0, timeout: float = 30.0, accept_json: bool = False):
    headers = {"User-Agent": USER_AGENT}
    if accept_json:
        headers["Accept"] = "application/json"
    if start:
        headers["Range"] = f"bytes={start}-"
    host = urllib.parse.urlsplit(url).hostname or ""
    token = policy.hf_token()
    hub_host = urllib.parse.urlsplit(policy.hf_endpoint()).hostname or ""
    if token and host == hub_host:
        headers["Authorization"] = f"Bearer {token}"
    return _opener.open(urllib.request.Request(url, headers=headers), timeout=timeout)


def _resolve_url(url: str) -> str:
    return url.replace(HF, policy.hf_endpoint())


def _validate_scheme(url: str) -> None:
    if urllib.parse.urlsplit(url).scheme not in {"https", "http"}:
        raise DownloadError(f"refusing non-http(s) URL: {url}")


def _hf_tree(repo: str, revision: str) -> list[dict]:
    """All files of a repo at a revision (follows the Hub's cursor pagination)."""
    endpoint = policy.hf_endpoint()
    url = f"{endpoint}/api/models/{repo}/tree/{revision}?recursive=true"
    files: list[dict] = []
    for _ in range(50):
        with _request(url, accept_json=True) as response:
            payload = json.loads(response.read().decode("utf-8"))
            link = response.headers.get("Link", "")
        files.extend(item for item in payload if item.get("type") == "file")
        next_url = ""
        for part in link.split(","):
            if 'rel="next"' in part:
                next_url = part.split(";")[0].strip().strip("<>")
        if not next_url:
            break
        url = next_url
    return files


def _matches(path: str, include: tuple[str, ...], exclude: tuple[str, ...]) -> bool:
    name = path.rsplit("/", 1)[-1]
    included = any(fnmatch.fnmatch(path, pattern) or fnmatch.fnmatch(name, pattern) for pattern in include)
    excluded = any(fnmatch.fnmatch(path, pattern) or fnmatch.fnmatch(name, pattern) for pattern in exclude)
    return included and not excluded


def plan(entry: ModelEntry) -> list[PlannedFile]:
    if entry.files:
        return [
            PlannedFile(
                url=_resolve_url(spec.url),
                path=spec.path,
                size=spec.size,
                sha256=spec.sha256,
                md5=spec.md5,
                extract=spec.extract,
            )
            for spec in entry.files
        ]
    if entry.hf is None:
        raise DownloadError(f"{entry.id} has no downloadable source; install it by hand")
    snap = entry.hf
    planned: list[PlannedFile] = []
    locked = catalog.locked_files(entry)
    if locked:
        # Pinned per-file hashes: no listing call, and a mirror cannot swap bytes.
        for item in locked:
            quoted = urllib.parse.quote(item["path"])
            planned.append(
                PlannedFile(
                    url=f"{policy.hf_endpoint()}/{snap.repo}/resolve/{snap.revision}/{quoted}",
                    path=f"{snap.dest}/{item['path']}",
                    size=int(item["size"]),
                    sha256=item.get("sha256", ""),
                    git_sha1=item.get("git_sha1", ""),
                )
            )
        return planned
    for item in _hf_tree(snap.repo, snap.revision):
        path = item["path"]
        if not _matches(path, snap.include, snap.exclude):
            continue
        lfs = item.get("lfs") or {}
        quoted = urllib.parse.quote(path)
        planned.append(
            PlannedFile(
                url=f"{policy.hf_endpoint()}/{snap.repo}/resolve/{snap.revision}/{quoted}",
                path=f"{snap.dest}/{path}",
                size=int(item.get("size") or lfs.get("size") or 0),
                sha256=str(lfs.get("oid") or ""),
                git_sha1="" if lfs else str(item.get("oid") or ""),
            )
        )
    if not planned:
        raise DownloadError(f"no files in {snap.repo}@{snap.revision[:12]} match the catalogue filter")
    return planned


def _verify(path: Path, planned: PlannedFile) -> str:
    """Returns the file's SHA-256 after checking every digest we know."""
    actual_size = path.stat().st_size
    if planned.size and actual_size != planned.size:
        raise DownloadError(
            f"{planned.path}: size {actual_size} != expected {planned.size} (truncated or replaced)"
        )
    sha = store.file_digest(path, "sha256")
    if planned.sha256 and sha != planned.sha256.lower():
        raise DownloadError(f"{planned.path}: SHA-256 mismatch — the download was corrupted or tampered with")
    if planned.md5 and store.file_digest(path, "md5") != planned.md5.lower():
        raise DownloadError(f"{planned.path}: MD5 mismatch — the download was corrupted or tampered with")
    if planned.git_sha1 and store.git_blob_sha1(path) != planned.git_sha1.lower():
        raise DownloadError(f"{planned.path}: content id mismatch — the download was corrupted")
    return sha


def _safe_extract(archive: Path, target: Path, kind: str) -> list[Path]:
    """Unpack without letting entries escape ``target`` or create links."""
    target = target.resolve()
    written: list[Path] = []

    def check(name: str) -> Path:
        destination = (target / name).resolve()
        if destination != target and target not in destination.parents:
            raise DownloadError(f"archive entry escapes the target folder: {name}")
        return destination

    if kind == "zip":
        with zipfile.ZipFile(archive) as bundle:
            for info in bundle.infolist():
                destination = check(info.filename)
                mode = (info.external_attr >> 16) & 0o777777
                if stat.S_ISLNK(mode):
                    raise DownloadError(f"archive contains a symlink: {info.filename}")
                if info.is_dir():
                    destination.mkdir(parents=True, exist_ok=True)
                    continue
                destination.parent.mkdir(parents=True, exist_ok=True)
                with bundle.open(info) as source, open(destination, "wb") as sink:
                    shutil.copyfileobj(source, sink)
                if mode & 0o111:
                    destination.chmod(0o755)
                written.append(destination)
    else:
        with tarfile.open(archive, "r:*") as bundle:
            for member in bundle.getmembers():
                destination = check(member.name)
                if member.issym() or member.islnk():
                    # llama.cpp tarballs ship versioned .so symlinks; recreate them
                    # only when they point inside the target folder.
                    base = destination.parent if member.issym() else target
                    link_target = (base / member.linkname).resolve()
                    if target not in link_target.parents:
                        raise DownloadError(f"archive link escapes the target folder: {member.name}")
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    if destination.exists() or destination.is_symlink():
                        destination.unlink()
                    if member.issym():
                        destination.symlink_to(member.linkname)
                    elif link_target.is_file():
                        shutil.copy2(link_target, destination)
                    else:
                        continue
                    written.append(destination)
                    continue
                if member.isdir():
                    destination.mkdir(parents=True, exist_ok=True)
                    continue
                if not member.isfile():
                    continue
                destination.parent.mkdir(parents=True, exist_ok=True)
                source = bundle.extractfile(member)
                if source is None:
                    continue
                with source, open(destination, "wb") as sink:
                    shutil.copyfileobj(source, sink)
                if member.mode & 0o111:
                    destination.chmod(0o755)
                written.append(destination)
    return written


class DownloadManager:
    def __init__(self, workers: int = 2) -> None:
        self._executor = ThreadPoolExecutor(max_workers=max(1, workers), thread_name_prefix="hub")
        self._jobs: dict[str, Job] = {}
        self._lock = threading.Lock()

    # ---- public API --------------------------------------------------------
    def submit(self, model_id: str) -> Job:
        entry = catalog.find(model_id)
        if entry is None:
            raise KeyError(f"unknown model: {model_id}")
        policy.require_download()
        with self._lock:
            for job in self._jobs.values():
                if job.model_id == model_id and job.state in {"queued", "running", "verifying"}:
                    return job
            job = Job(model_id=model_id, bytes_total=entry.size_bytes)
            self._jobs[job.id] = job
            self._trim()
        self._executor.submit(self._run, job, entry)
        return job

    def cancel(self, job_id: str) -> Job:
        job = self._jobs.get(job_id)
        if job is None:
            raise KeyError(f"unknown job: {job_id}")
        job.cancel_event.set()
        if job.state == "queued":
            job.state = "cancelled"
            job.finished_at = time.time()
        return job

    def get(self, job_id: str) -> Job | None:
        return self._jobs.get(job_id)

    def jobs(self) -> list[dict]:
        with self._lock:
            ordered = sorted(self._jobs.values(), key=lambda job: job.created_at, reverse=True)
        return [job.public() for job in ordered]

    def active_for(self, model_id: str) -> Job | None:
        for job in self._jobs.values():
            if job.model_id == model_id and job.state in {"queued", "running", "verifying"}:
                return job
        return None

    def wait(self, job_id: str, timeout: float = 3600.0) -> Job:
        deadline = time.time() + timeout
        job = self._jobs[job_id]
        while job.state in {"queued", "running", "verifying"} and time.time() < deadline:
            time.sleep(0.1)
        return job

    # ---- internals ---------------------------------------------------------
    def _trim(self) -> None:
        finished = [job for job in self._jobs.values() if job.state in {"done", "failed", "cancelled"}]
        finished.sort(key=lambda job: job.finished_at)
        for job in finished[:-50]:
            self._jobs.pop(job.id, None)

    def _run(self, job: Job, entry: ModelEntry) -> None:
        if job.cancel_event.is_set():
            return
        job.state = "running"
        job.started_at = time.time()
        try:
            policy.require_download()
            files = plan(entry)
            job.files_total = len(files)
            job.bytes_total = sum(item.size for item in files) or entry.size_bytes
            self._check_disk(files)
            recorded: list[dict] = []
            for planned in files:
                if job.cancel_event.is_set():
                    raise Cancelled()
                recorded.extend(self._fetch(job, planned))
                job.files_done += 1
            revision = entry.hf.revision if entry.hf else ""
            source = f"hf:{entry.hf.repo}" if entry.hf else files[0].url
            store.write_manifest(entry, recorded, source=source, revision=revision)
            job.bytes_done = job.bytes_total
            job.state = "done"
            logger.info("installed %s (%d files)", entry.id, len(recorded))
        except Cancelled:
            job.state = "cancelled"
        except policy.OfflineError as error:
            job.state = "failed"
            job.error = str(error)
        except (DownloadError, OSError, ValueError, urllib.error.URLError) as error:
            job.state = "failed"
            job.error = _describe(error)
            logger.warning("download of %s failed: %s", entry.id, job.error)
        except Exception as error:  # pragma: no cover - never leave a job hanging
            job.state = "failed"
            job.error = f"unexpected error: {error}"
            logger.exception("download of %s crashed", entry.id)
        finally:
            job.current = ""
            job.finished_at = time.time()

    def _check_disk(self, files: list[PlannedFile]) -> None:
        needed = 0
        for planned in files:
            destination = store.safe_join(planned.path)
            if destination.exists() and planned.size and destination.stat().st_size == planned.size:
                continue
            part = destination.with_name(destination.name + ".part")
            have = part.stat().st_size if part.exists() else 0
            needed += max(0, planned.size - have)
            if planned.extract:
                needed += planned.size * 3
        base = store.models_dir()
        base.mkdir(parents=True, exist_ok=True)
        free = shutil.disk_usage(base).free
        if needed + DISK_MARGIN > free:
            raise DownloadError(
                f"not enough disk space: need {needed / 1e9:.2f} GB plus margin, "
                f"{free / 1e9:.2f} GB free in {base}"
            )

    def _fetch(self, job: Job, planned: PlannedFile) -> list[dict]:
        _validate_scheme(planned.url)
        destination = store.safe_join(planned.path)
        destination.parent.mkdir(parents=True, exist_ok=True)
        job.current = planned.path

        # Already present and intact (e.g. shared Kokoro voices, a re-run).
        if destination.exists() and not planned.extract:
            try:
                sha = _verify(destination, planned)
                job.bytes_done += planned.size or destination.stat().st_size
                return [{"path": planned.path, "size": destination.stat().st_size, "sha256": sha}]
            except DownloadError:
                destination.unlink()

        part = destination.with_name(destination.name + ".part")
        attempt = 0
        base_done = job.bytes_done
        while True:
            attempt += 1
            have = part.stat().st_size if part.exists() else 0
            if planned.size and have > planned.size:
                part.unlink()
                have = 0
            try:
                self._stream(job, planned, part, have, base_done)
                break
            except Cancelled:
                raise
            except (urllib.error.URLError, OSError, TimeoutError) as error:
                if isinstance(error, urllib.error.HTTPError) and error.code in {401, 403, 404, 410}:
                    raise DownloadError(_describe(error)) from error
                if attempt >= RETRIES:
                    raise DownloadError(f"{planned.path}: {_describe(error)} after {attempt} attempts") from error
                time.sleep(min(30, 2 ** attempt))

        job.state = "verifying"
        try:
            sha = _verify(part, planned)
        except DownloadError:
            part.unlink(missing_ok=True)
            raise
        finally:
            if job.state == "verifying":
                job.state = "running"
        part.replace(destination)

        if planned.extract:
            target = destination.parent
            written = _safe_extract(destination, target, planned.extract)
            destination.unlink()
            records = []
            for path in written:
                if path.is_symlink() or not path.is_file():
                    continue
                relative = path.resolve().relative_to(store.models_dir().resolve()).as_posix()
                records.append({"path": relative, "size": path.stat().st_size, "sha256": ""})
            return records
        return [{"path": planned.path, "size": destination.stat().st_size, "sha256": sha}]

    def _stream(self, job: Job, planned: PlannedFile, part: Path, have: int, base_done: int) -> None:
        with _request(planned.url, start=have, timeout=60.0) as response:
            status = getattr(response, "status", 200)
            if have and status != 206:
                have = 0  # server ignored the range: start over
            mode = "ab" if have else "wb"
            window_start = time.time()
            window_bytes = 0
            written = have
            with open(part, mode) as sink:
                while True:
                    if job.cancel_event.is_set():
                        raise Cancelled()
                    block = response.read(CHUNK)
                    if not block:
                        break
                    sink.write(block)
                    written += len(block)
                    window_bytes += len(block)
                    job.bytes_done = base_done + written
                    elapsed = time.time() - window_start
                    if elapsed >= 1.0:
                        job.speed_bps = window_bytes / elapsed
                        window_start = time.time()
                        window_bytes = 0
        if planned.size and written < planned.size:
            raise OSError(f"connection closed at {written}/{planned.size} bytes")


def _describe(error: BaseException) -> str:
    if isinstance(error, urllib.error.HTTPError):
        hints = {
            401: "the model host asked for credentials (set NOTEVOICE_HF_TOKEN for gated models)",
            403: "the model host refused access (gated model or blocked network)",
            404: "the file is no longer at the pinned location",
            429: "the model host is rate limiting; retry in a few minutes",
        }
        return f"HTTP {error.code}: {hints.get(error.code, error.reason)}"
    if isinstance(error, urllib.error.URLError):
        return f"network error: {error.reason} (check the connection, proxy or NOTEVOICE_HF_ENDPOINT mirror)"
    return str(error)


manager = DownloadManager()
