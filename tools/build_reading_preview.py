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

def build(output):
    if output.exists():raise ValueError('Preview directory already exists')
    shutil.copytree(ROOT/'site',output)
    from lib.visualize import mount_visualize
    mount_visualize(output)
    total=0
    reused=0
    def acquire(path,expected=None):
        nonlocal total,reused
        if path.startswith('/') or '..' in path.split('/') or ':' in path:
            raise ValueError('Unsafe preview artifact path')
        raw=None
        cache=os.environ.get('PAGES_PREVIEW_CACHE')
        if expected and cache:
            result=subprocess.run([native_archive_binary(),'read-bound',cache,path,expected],capture_output=True)
            if result.returncode==0:
                raw=result.stdout;reused+=1
            elif result.returncode!=3:
                raise ValueError(result.stderr.decode(errors='replace'))
        if raw is None:raw,transferred=download(path)
        else:transferred=0
        total+=transferred
        if total>384*1024*1024:raise ValueError('Preview input budget exceeded: '+path)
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
            or architecture['entries'][-1].get('atlas_graph_digest')!=current['atlas_graph_digest']):
        raise ValueError('Architecture history binding mismatch')
    graph=json.loads(acquire('data/pages-atlas-view.v1.json',current['atlas_graph_digest']))
    if graph['source_snapshot']['truth_release_digest']!=current['truth_release_digest']:raise ValueError('Graph release mismatch')
    snapshots=[]
    # A PR preview needs the current release, adjacent comparisons and baseline.
    # Keep the real history index, but bound downloaded Library observations as
    # the public archive grows. Production publication still retains all history.
    preview_entries = [index['entries'][0]] + index['entries'][-8:]
    preview_entries = list({entry['digest']: entry for entry in preview_entries}.values())
    for entry in preview_entries:
        snapshot=archive_json(entry,acquire(entry['path'],entry['digest']))
        if snapshot.get('truth_release_digest')!=entry['truth_release_digest'] or snapshot.get('atlas_graph_digest')!=entry['atlas_graph_digest']:
            raise ValueError('Archived snapshot binding mismatch')
        snapshots.append(snapshot)
    if index.get('timeline'):
        timeline=index['timeline'];acquire(timeline['path'],timeline['digest'])
    # Exercise all published Evolution observations in the bound history.
    for entry in architecture['entries']:
        payload=json.loads(acquire(entry['path'],entry['digest']))
        if any(payload.get(k)!=entry.get(k) for k in ('truth_release_digest','atlas_graph_digest')):
            raise ValueError('Architecture snapshot binding mismatch')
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
    render_knowledge_site(graph,output)
    render_research(snapshots[-1],output,current)
    for key in ('graph','layout'):
        entry=startup[key];acquire(entry['path'],entry['digest'])
    if fast:=startup.get('fast'):
        for entry in [fast['graph'],fast['layout'],*fast['details']]:
            acquire(entry['path'],entry['digest'])
    subprocess.run([str(Path(native_archive_binary()).with_name('pages-archive-store')),
        'preview-transport',str(output)],check=True)
    report={'source':'published-pages-data','truth_release_digest':current['truth_release_digest'],
        'atlas_graph_digest':current['atlas_graph_digest'],'source_commit':current['source_commit'],
        'snapshot_count':len(snapshots),'architecture_count':len(architecture['entries']),
        'library_preview_paths':[entry['path'] for entry in preview_entries],
        'problem_count':len(snapshots[-1]['problems']),'network_bytes':total,
        'reused_verified_objects':reused,'deployment':False}
    (output/'preview-inputs.json').write_text(json.dumps(report,indent=2)+'\n')
    return report

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('output',type=Path)
    print(json.dumps(build(parser.parse_args().output),indent=2))
