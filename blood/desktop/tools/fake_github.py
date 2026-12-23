"""Local fake of the GitHub endpoints Sup uses, served from the demo data.

fake_github.py PORT [MODE]   MODE: ok slow slowwrite fail signin imgdiff update badsum unsigned hang
MODE many gives PR 1428's description 95 distinct images. FAKE_UPDATE_ZIP is the archive the update modes serve; FAKE_LOG records requests (whether
they carried the dummy token, never a header). Listens on 127.0.0.1 only.
"""
import hashlib, json, os, re, sys, tempfile, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
ROOT=os.path.join(os.path.dirname(os.path.abspath(__file__)),'../../../../baseline/core/testdata')
ZIP=os.environ.get('FAKE_UPDATE_ZIP','')
MODE=sys.argv[2] if len(sys.argv)>2 else 'ok'
text=open(ROOT+'/demo.json').read()
text=re.sub(r'demo:([a-z]+)', 'http://127.0.0.1:'+sys.argv[1]+r'/user-attachments/assets/\1', text)
D=json.loads(text)
P={(e['pr']['repository']['name'],e['pr']['number']):e for e in D['prs']}
if MODE=='imgdiff':
    bin=lambda n,a,b: f"diff --git a/{n} b/{n}\n{a}index 111..222 100644\nBinary files {b} differ\n"
    P[('kestrel-desktop',1428)]['patch']=bin('Assets/chart.png','',"a/Assets/chart.png and b/Assets/chart.png")+bin('Assets/new.png','new file mode 100644\n',"/dev/null and b/Assets/new.png")+P[('kestrel-desktop',1428)]['patch']
if MODE=='many':
    P[('kestrel-desktop',1428)]['detail']['body']=''.join(f"![shot {i}](http://127.0.0.1:{sys.argv[1]}/user-attachments/assets/billing?n={i})\n\n" for i in range(95))
    P[('kestrel-desktop',1428)]['detail']['bodyHTML']=''
LOG=open(os.environ.get('FAKE_LOG') or os.path.join(tempfile.gettempdir(),'fake_github.log'),'a')
polls=[0]
class H(BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def send(self,code,body,ct='application/json'):
        if not isinstance(body,bytes): body=json.dumps(body).encode()
        self.send_response(code); self.send_header('Content-Type',ct); self.send_header('Content-Length',str(len(body))); self.end_headers(); self.wfile.write(body)
    def note(self,what):
        a=self.headers.get('Authorization','')
        LOG.write(f"{self.command} {self.path} auth={'test-token' if a=='Bearer test-token' else ('none' if not a else 'OTHER')} {what} t={time.time():.4f}\n"); LOG.flush()
    def do_GET(self):
        self.note('')
        if MODE=='slow': time.sleep(20)
        base='http://127.0.0.1:'+sys.argv[1]
        if self.path.startswith('/repos/superultrainc/sup/releases'):
            if MODE not in ('update','badsum','unsigned','hang'): return self.send(200,[])
            size=os.path.getsize(ZIP) if ZIP else 6343000
            return self.send(200,[{'tag_name':'v9.9.0','body':'- Faster list\n- Image diffs','html_url':base,'assets':[{'name':'Sup-9.9.0-macos-arm64.zip','size':size,'browser_download_url':base+'/dl/app.zip'},{'name':'SHA256SUMS.txt','browser_download_url':base+'/dl/sums'}]}])
        if self.path=='/dl/sums':
            good=ZIP and MODE!='badsum'
            sum=hashlib.sha256(open(ZIP,'rb').read()).hexdigest() if good else '0'*64
            return self.send(200,(sum+'  Sup-9.9.0-macos-arm64.zip\n').encode(),'text/plain')
        if self.path=='/dl/app.zip':
            data=open(ZIP,'rb').read() if ZIP else b'not the archive'
            if MODE!='hang': return self.send(200,data,'application/zip')
            # A download that stalls halfway, for cancel and progress checks.
            self.send_response(200); self.send_header('Content-Length',str(len(data))); self.end_headers()
            self.wfile.write(data[:len(data)//2]); self.wfile.flush(); time.sleep(40); return
        m=re.match(r'/user-attachments/assets/([a-z]+)',self.path)
        if m: return self.send(200,open(f'{ROOT}/images/{m[1]}.png','rb').read(),'image/png')
        m=re.match(r'/repos/[^/]+/[^/]+/contents/(.+)\?ref=(.*)$',self.path)
        if m: return self.send(200,open(f"{ROOT}/images/{'billing' if m[2]=='main' else 'darkmode'}.png",'rb').read(),'image/png')
        m=re.match(r'/repos/[^/]+/([^/]+)/pulls/(\d+)$',self.path)
        if m and (m[1],int(m[2])) in P: return self.send(200,P[(m[1],int(m[2]))]['patch'].encode(),'text/plain')
        self.send(404,{'message':'Not Found'})
    def do_PUT(self):
        self.note('star'); self.send_response(204); self.send_header('Content-Length','0'); self.end_headers()
    def do_POST(self):
        body=self.rfile.read(int(self.headers.get('Content-Length',0))).decode()
        if self.path=='/login/device/code':
            self.note('device'); return self.send(200,{'device_code':'dev123','user_code':'WXYZ-4829','verification_uri':'https://github.com/login/device','expires_in':900,'interval':5})
        if self.path=='/login/oauth/access_token':
            polls[0]+=1; self.note('poll')
            if MODE=='signin' and polls[0]>=2: return self.send(200,{'access_token':'fake-oauth-token'})
            return self.send(200,{'error':'authorization_pending'})
        if MODE=='slowwrite' and (body.lstrip('{ "').startswith('query') is False or '/reviews' in self.path) and ('mutation' in body or '/reviews' in self.path):
            self.note('write-start'); time.sleep(3); self.note('write-done'); return self.send(200,{'data':{}})
        q=json.loads(body)['query']
        self.note(q[:40].replace('\n',' '))
        if MODE=='slow': time.sleep(20)
        if MODE=='fail': return self.send(502,{'message':'Server Error'})
        if q.startswith('{ viewer'):
            return self.send(200,{'data':{'viewer':{'login':'mchen-dev','organizations':{'nodes':[{'login':'kestrel-labs'},{'login':'kestrel-infra'}]}}}})
        if 'search(query' in q:
            org=re.search(r'org:([\w-]+)',q)
            rows=[e['pr'] for e in D['prs'] if not org or e['pr']['repository']['owner']['login']==org[1]]
            return self.send(200,{'data':{'search':{'issueCount':len(rows),'pageInfo':{'endCursor':None,'hasNextPage':False},'nodes':rows}}})
        parts=re.findall(r'(p\d+): repository\(owner: "[^"]+", name: "([^"]+)"\) \{ pullRequest\(number: (\d+)\)',q)
        if parts:
            return self.send(200,{'data':{a:{'pullRequest':P[(n,int(k))]['pr']} for a,n,k in parts}})
        m=re.search(r'name: "([^"]+)"\)',q); n=re.search(r'pullRequest\(number: (\d+)',q)
        if m and n:
            return self.send(200,{'data':{'repository':{'pullRequest':P[(m[1],int(n[1]))]['detail']}}})
        self.send(200,{'data':{}})
ThreadingHTTPServer.request_queue_size=128
ThreadingHTTPServer(('127.0.0.1',int(sys.argv[1])),H).serve_forever()
