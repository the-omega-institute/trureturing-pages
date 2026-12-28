"""Generate a PR-only preview from verified public release data. Never deploy."""
import argparse
import base64
import gzip
from hashlib import sha256
import io
import json
import os
import re
from pathlib import Path
import shutil
import sys
import subprocess
from time import monotonic
from urllib.request import Request, urlopen
from urllib.parse import urljoin

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT))
from lib.living_library import validate_index, archive_json, render_research, native_archive_binary
from lib.knowledge_pages import render_knowledge_site
from lib.vertical_smoke import MAX_FILE_BYTES
# The repository alias redirects to HTTP and a separate, older cache view.
BASE='https://www.trureturing.org/'
MAX_TRANSFER_BYTES=64*1024*1024
MAX_PREVIEW_BYTES=384*1024*1024


def download(path):
    """Decode HTTP gzip while hashing/storing the original artifact bytes.

    Keep the existing 64 MiB transfer budget and the production consumer's
    expanded-file bound. A .gz artifact can itself have HTTP gzip encoding;
    decoding the transport must preserve that artifact's own compression.
    """
    # The Pages custom-domain redirect is served through a CDN that rejects
    # Python's default ``Python-urllib`` user agent. Identify this bounded
    # read-only preview client explicitly so immutable public artifacts remain
    # fetchable after the redirect.
    if (re.fullmatch(r'data/(?:architecture|library|atlas-startup|spaces)/[a-f0-9]{64}\.json(?:\.gz)?',path)
            or path == 'data/pages-atlas-view.v1.json'):
        result=subprocess.run([str(Path(native_archive_binary()).with_name('pages-archive-store')),
            'fetch-report',BASE,path],capture_output=True,check=True)
        report=json.loads(result.stdout)
        raw=base64.b64decode(report['payload_base64'],validate=True)
        transferred=report['network_bytes']
        # Rust meters HTTP bytes before decoding HTTP gzip or the immutable
        # gzip object. Either can make the wire count smaller than this payload.
        if type(transferred) is not int or transferred < 1 or transferred > MAX_TRANSFER_BYTES:
            raise ValueError('Preview input budget exceeded: '+path)
        if len(raw)>MAX_FILE_BYTES:raise ValueError('Preview expanded artifact budget exceeded: '+path)
        return raw,transferred
    request=Request(urljoin(BASE,path),headers={
        'Accept-Encoding': 'gzip',
        'User-Agent': 'trureturing-pages-preview/1.0',
    })
    with urlopen(request,timeout=60) as response:
        raw=response.read(MAX_TRANSFER_BYTES+1)
        encoding=response.headers.get('Content-Encoding','identity').strip().lower()
    transferred=len(raw)
    if transferred>MAX_TRANSFER_BYTES:
        raise ValueError('Preview input budget exceeded: '+path)
    if encoding=='gzip':
        with gzip.GzipFile(fileobj=io.BytesIO(raw)) as stream:
            raw=stream.read(MAX_FILE_BYTES+1)
        if len(raw)>MAX_FILE_BYTES:
            raise ValueError('Preview expanded artifact budget exceeded: '+path)
    elif encoding!='identity':
        raise ValueError('Unsupported preview HTTP content encoding: '+encoding)
    return raw,transferred


def prepare_library(entries, acquire):
    # The browser needs all selected files, but only the latest graph is used
    # by the renderer. Check each earlier document with the Library verifier.
    for entry in entries[:-1]:
        raw=acquire(entry['path'],entry['digest'])
        check=subprocess.run([native_archive_binary(),'verify-snapshot',entry['path'],
                        entry['truth_release_digest'],entry['atlas_graph_digest']],input=raw,capture_output=True)
        if check.returncode:
            raise ValueError('Archived snapshot binding mismatch: '+check.stderr.decode(errors='replace'))
    current=entries[-1]
    snapshot=archive_json(current,acquire(current['path'],current['digest']))
    if any(snapshot.get(k)!=current[k] for k in ('truth_release_digest','atlas_graph_digest')):
        raise ValueError('Archived snapshot binding mismatch')
    return snapshot


def prepare_architecture(entries, output, acquire):
    # A missing or stale cache entry still goes through the original metered
    # download. Only bytes checked and written by the verifier count as hits.
    restored=set()
    if cache:=os.environ.get('PAGES_PREVIEW_CACHE'):
        result=subprocess.run([str(Path(native_archive_binary()).with_name('pages-archive-store')),
            'preview-architecture',cache,str(output)],input=json.dumps(entries).encode(),
            capture_output=True)
        if result.returncode:
            raise ValueError(result.stderr.decode(errors='replace'))
        restored=set(json.loads(result.stdout))
    for i,entry in enumerate(entries):
        if i in restored:continue
        payload=json.loads(acquire(entry['path'],entry['digest'],use_cache=False))
        if (payload.get('schema_version')!='pages-architecture-snapshot.v1'
                or any(payload.get(k)!=entry[k] for k in ('truth_release_digest','atlas_graph_digest'))):
            raise ValueError('Architecture snapshot binding mismatch')
    return len(restored)


def prepare_startup(startup, output, remaining_bytes):
    entries=[startup['graph'],startup['layout']]
    if fast:=startup.get('fast'):
        entries.extend([fast['graph'],fast['layout'],*fast['details']])
    request={'cache':os.environ.get('PAGES_PREVIEW_CACHE') or None,
             'entries':entries,'remaining_bytes':remaining_bytes}
    result=subprocess.run([str(Path(native_archive_binary()).with_name('pages-archive-store')),
        'preview-startup',str(output)],input=json.dumps(request).encode(),capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.decode(errors='replace'))
    report=json.loads(result.stdout)
    count=report['network_bytes']
    if type(count) is not int or not 0<=count<=remaining_bytes:
        raise ValueError('Preview input budget exceeded: Atlas startup')
    return count,report['reused_verified_objects']


def build(output):
    if output.exists():raise ValueError('Preview directory already exists')
    started=monotonic()
    def progress(stage):
        print(f'Preview {stage} complete after {monotonic()-started:.1f}s',file=sys.stderr,flush=True)
    shutil.copytree(ROOT/'site',output)
    from lib.visualize import mount_visualize
    mount_visualize(output)
    total=0
    reused=0
    def acquire(path,expected=None,*,use_cache=True):
        nonlocal total,reused
        if path.startswith('/') or '..' in path.split('/') or ':' in path:
            raise ValueError('Unsafe preview artifact path')
        raw=None
        cache=os.environ.get('PAGES_PREVIEW_CACHE')
        if use_cache and expected and cache:
            result=subprocess.run([native_archive_binary(),'read-bound',cache,path,expected],capture_output=True)
            if result.returncode==0:
                raw=result.stdout;reused+=1
            elif result.returncode!=3:
                raise ValueError(result.stderr.decode(errors='replace'))
        if raw is None:raw,transferred=download(path)
        else:transferred=0
        total+=transferred
        if total>MAX_PREVIEW_BYTES:raise ValueError('Preview input budget exceeded: '+path)
        if expected and 'sha256:'+sha256(raw).hexdigest()!=expected:raise ValueError('Artifact digest mismatch: '+path)
        destination=output/path;destination.parent.mkdir(parents=True,exist_ok=True);destination.write_bytes(raw)
        return raw
    # Bind all live indexes together before the much longer archive reads and
    # rendering. A deployment during that work can replace the live indexes.
    index=validate_index(json.loads(acquire('data/library-history.v1.json')))
    current=index['entries'][-1]
    manifest=json.loads(acquire('data/pages-atlas-manifest.v1.json'))
    if manifest.get('schema_version')!='pages-atlas-manifest.v1' or any(manifest.get(k)!=current[k] for k in ('truth_release_digest','atlas_graph_digest')):
        raise ValueError('The served Library and Atlas disagree')
    startup=json.loads(acquire('data/atlas-startup.v1.json'))
    for key in ('truth_release_digest','atlas_graph_digest'):
        if startup.get(key)!=manifest.get(key):raise ValueError('Startup binding mismatch')
    architecture=json.loads(acquire('data/architecture-history.v1.json'))
    if (architecture.get('schema_version')!='pages-architecture-history.v1'
            or architecture.get('current_truth_release_digest')!=current['truth_release_digest']
            or not architecture.get('entries')
            or architecture['entries'][-1].get('truth_release_digest')!=current['truth_release_digest']
            or architecture['entries'][-1].get('atlas_graph_digest')!=current['atlas_graph_digest']):
        raise ValueError('Architecture history binding mismatch')
    graph=json.loads(acquire('data/pages-atlas-view.v1.json',current['atlas_graph_digest']))
    if graph['source_snapshot']['truth_release_digest']!=current['truth_release_digest']:raise ValueError('Graph release mismatch')
    progress('index and graph checks')
    # A PR preview needs the current release, adjacent comparisons and baseline.
    # Keep the real history index, but bound downloaded Library observations as
    # the public archive grows. Production publication still retains all history.
    preview_entries = [index['entries'][0]] + index['entries'][-8:]
    preview_entries = list({entry['digest']: entry for entry in preview_entries}.values())
    snapshot=prepare_library(preview_entries,acquire)
    if index.get('timeline'):
        timeline=index['timeline'];acquire(timeline['path'],timeline['digest'])
    progress('Library')
    # Exercise all published Evolution observations in the bound history.
    reused_history=prepare_architecture(architecture['entries'],output,acquire)
    progress('architecture history')
    # Complete the bound archive reads before spending minutes on rendering.
    transferred,restored=prepare_startup(startup,output,MAX_PREVIEW_BYTES-total)
    total+=transferred
    reused+=restored
    progress('startup files')
    # Optional diagnostics are still validated by their existing client boundary.
    from urllib.error import HTTPError
    try:acquire('data/version-status.v1.json')
    except HTTPError as error:
        if error.code!=404:raise
    # Include current feed-only papers in browser acceptance, just as deployment
    # does. An editorial-only preview missed the newest arXiv placeholder cards.
    acquire('assets/research-updates.json')
    from lib.research_translations import fetch_cache, canonical, ASSET_PATH
    (output / ASSET_PATH).write_bytes(canonical(fetch_cache('the-omega-institute/trureturing-pages', BASE)) + b'\n')
    from lib.publication_previews import prepare_previews
    prepare_previews(output)
    progress('research inputs')
    render_knowledge_site(graph,output)
    progress('knowledge pages')
    render_research(snapshot,output,current)
    progress('research pages')
    subprocess.run([str(Path(native_archive_binary()).with_name('pages-archive-store')),
        'preview-transport',str(output)],check=True)
    report={'source':'published-pages-data','truth_release_digest':current['truth_release_digest'],
        'atlas_graph_digest':current['atlas_graph_digest'],'source_commit':current['source_commit'],
        'snapshot_count':len(preview_entries),'architecture_count':len(architecture['entries']),
        'library_preview_paths':[entry['path'] for entry in preview_entries],
        'problem_count':len(snapshot['problems']),'network_bytes':total,
        'reused_verified_objects':reused+reused_history,'deployment':False}
    (output/'preview-inputs.json').write_text(json.dumps(report,indent=2)+'\n')
    return report

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('output',type=Path)
    print(json.dumps(build(parser.parse_args().output),indent=2))
