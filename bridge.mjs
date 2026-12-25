import {readFileSync} from 'node:fs'
import http from 'node:http'
import {createHash, randomUUID} from 'node:crypto'
import {Readable} from 'node:stream'
import {pipeline} from 'node:stream/promises'
import {pathToFileURL} from 'node:url'

const api = 'https://api.openai.com/v1'
const settings=JSON.parse(readFileSync(new URL('./gateway.json',import.meta.url),'utf8').replace(/^\uFEFF/,''))
const port=settings.port===undefined?18341:settings.port
if(!Number.isInteger(port) || port<1024 || port>65535) throw Error('Invalid gateway port')
if (!Array.isArray(settings.convertModels) || !settings.convertModels.every(m=>typeof m==='string' && /^[^*\s]+\*?$/.test(m))
    || !Array.isArray(settings.allowedOrigins) || !settings.allowedOrigins.every(o=>typeof o==='string' && /^https?:\/\//.test(o) && new URL(o).origin===o)) {
  throw Error('Invalid gateway.json')
}
const isAstra = model => /^gpt-6\.3-astra(?:-|$)/.test(model)
const cache = new Map()
const stats = {service:'OpenAILocalGateway',gatewayVersion:2,active:0,forwarded:0, converted:0, completed:0, toolCalls:0, toolResults:0, lastStatus:0}
const hash = value => createHash('sha256').update(value).digest('hex')
const keyFor = (scope,c) => hash(JSON.stringify([scope,c.call_id,c.name,c.arguments]))

// 仅保留工具回合所需的加密推理项，按调用与密钥隔离。
function remember(scope, output) {
  let pending = []
  for (const item of output) {
    if (item.type === 'reasoning' && item.encrypted_content) pending.push(item)
    if (item.type === 'function_call' && pending.length) {
      cache.set(keyFor(scope,item),{items:pending,expires:Date.now()+900000})
      pending = []
      while (cache.size > 64) cache.delete(cache.keys().next().value)
    }
  }
}
setInterval(()=>{for(const [k,v] of cache) if(v.expires<Date.now()) cache.delete(k)},60000).unref()

export function convert(b,scope) {
  const input = []
  for(const m of b.messages) {
    if(m.role==='tool') {
      input.push({type:'function_call_output',call_id:m.tool_call_id,output:typeof m.content==='string'?m.content:JSON.stringify(m.content)})
      continue
    }
    if(m.content!=null && (m.content!=='' || !m.tool_calls?.length)) {
      const content = Array.isArray(m.content) ? m.content.map(p=>{
        if(p.type==='image_url') return {type:'input_image',image_url:p.image_url.url,detail:p.image_url.detail??'auto'}
        if(p.type==='text') return {type:'input_text',text:p.text}
        throw Error('Unsupported message part')
      }) : m.content
      input.push({role:m.role,content})
    }
    for(const t of m.tool_calls??[]) {
      const call = {type:'function_call',call_id:t.id,name:t.function.name,arguments:t.function.arguments}
      const cached = cache.get(keyFor(scope,call))
      if(cached && cached.expires>Date.now()) input.push(...cached.items)
      input.push(call)
    }
  }
  const req = {model:b.model,input,stream:!!b.stream,store:false}
  const effort=b.reasoning_effort
  if(isAstra(b.model)) {
    req.reasoning={effort:['low','medium','high','xhigh'].includes(effort)?effort:'low'}
  } else {
    if(effort!=null) req.reasoning={effort}
    if(!effort || effort==='none') {
      for(const k of ['temperature','top_p']) if(b[k]!=null) req[k]=b[k]
    }
  }
  if(req.reasoning || b.tools?.length) req.include=['reasoning.encrypted_content']
  if(b.tools?.length) {
    req.tools=b.tools.map(t=>({type:'function',name:t.function.name,description:t.function.description,parameters:t.function.parameters,strict:t.function.strict??false}))
    req.tool_choice=b.tool_choice?.function?{type:'function',name:b.tool_choice.function.name}:b.tool_choice??'auto'
    req.parallel_tool_calls=b.parallel_tool_calls??false
  }
  if(b.response_format?.type==='json_object') req.text={format:{type:'json_object'}}
  if(b.response_format?.type==='json_schema') req.text={format:{type:'json_schema',...b.response_format.json_schema}}
  const limit=b.max_completion_tokens??b.max_tokens
  if(limit!=null) req.max_output_tokens=limit
  return req
}

function result(r,scope) {
  if(!r.output || !['completed','incomplete'].includes(r.status)) throw Error('Incomplete response')
  const calls=r.output.filter(i=>i.type==='function_call' && i.status!=='incomplete').map(i=>({type:'function',id:i.call_id,function:{name:i.name,arguments:i.arguments}}))
  const content=r.output.filter(i=>i.type==='message').flatMap(i=>i.content).map(p=>p.text??p.refusal??'').join('')
  const usage={prompt_tokens:r.usage?.input_tokens??0,completion_tokens:r.usage?.output_tokens??0,total_tokens:r.usage?.total_tokens??0}
  if(r.status==='completed') {
    remember(scope,r.output)
    stats.completed++
    stats.toolCalls+=calls.length
  } else calls.length=0
  return {content,calls,usage,finish:r.status==='incomplete'?'length':calls.length?'tool_calls':'stop'}
}

export async function translate(up,res,b,scope) {
  const base={id:'chatcmpl-'+randomUUID(),created:Math.floor(Date.now()/1000),model:b.model}
  if(!b.stream) {
    const {content,calls,usage,finish}=result(await up.json(),scope)
    const message={role:'assistant',content}
    if(calls.length) message.tool_calls=calls
    return json(res,200,{...base,object:'chat.completion',choices:[{index:0,message,finish_reason:finish}],usage})
  }
  res.writeHead(200,{'Content-Type':'text/event-stream; charset=utf-8','Cache-Control':'no-store'})
  const chunk=(delta,finish_reason=null)=>res.write('data: '+JSON.stringify({...base,object:'chat.completion.chunk',choices:[{index:0,delta,finish_reason}],...(b.stream_options?.include_usage?{usage:null}:{})})+'\n\n')
  chunk({role:'assistant'})
  let buf='', sent=false
  for await(const data of up.body.pipeThrough(new TextDecoderStream())) {
    buf+=data
    const lines=buf.split('\n')
    buf=lines.pop()
    for(const line of lines) {
      if(!line.startsWith('data:')) continue
      const raw=line.slice(5).trim()
      if(!raw || raw==='[DONE]') continue
      const e=JSON.parse(raw)
      if(e.type==='response.output_text.delta'||e.type==='response.refusal.delta') {
        chunk({content:e.delta})
        sent=true
      }
      if(e.type==='error'||e.type==='response.failed') throw Error('Upstream error')
      if(e.type==='response.completed'||e.type==='response.incomplete') {
        const {content,calls,finish,usage}=result(e.response,scope)
        if(!sent && content) chunk({content})
        if(calls.length) chunk({tool_calls:calls.map((c,index)=>({...c,index}))})
        chunk({},finish)
        if(b.stream_options?.include_usage) {
          res.write('data: '+JSON.stringify({...base,object:'chat.completion.chunk',choices:[],usage})+'\n\n')
        }
        return res.end('data: [DONE]\n\n')
      }
    }
  }
  throw Error('Stream ended early')
}

function json(res,status,v) {
  res.writeHead(status,{'Content-Type':'application/json','Cache-Control':'no-store'})
  res.end(JSON.stringify(v))
}
const postPaths=new Set(['/chat/completions','/responses','/responses/compact','/embeddings',
  '/audio/transcriptions','/audio/translations','/audio/speech','/images/generations',
  '/images/edits','/images/variations','/completions','/moderations'])
const requestHeaders=['authorization','content-type','openai-organization','openai-project','openai-beta','x-client-request-id']
const responseHeaders=['x-request-id','retry-after','openai-processing-ms']

function fail(res,status,message,param) {
  return json(res,status,{error:{message,type:status>=500?'api_error':'invalid_request_error',param}})
}

// 三种入口共享同一固定上游，客户端不能通过路径指定任意目标地址。
function route(url,method) {
  const split=url.indexOf('?')
  const path=split<0?url:url.slice(0,split)
  const query=split<0?'':url.slice(split)
  const match=/^\/(?:(convert|direct)\/)?(?:v1\/)?([^?#]+?)\/?$/.exec(path)
  if(!match) return
  const endpoint='/'+match[2]
  if(method==='GET' && /^\/models(?:\/[a-zA-Z0-9][\w.:-]*)?$/.test(endpoint)
      || method==='POST' && postPaths.has(endpoint)) {
    return {endpoint,query,mode:match[1]??'auto'}
  }
}

function validate(b) {
  if(!Array.isArray(b.messages)||!b.messages.length) return 'messages'
  if(b.n!=null && b.n!==1) return 'n'
  if(b.stream!=null && typeof b.stream!=='boolean') return 'stream'
  if(b.tools!=null && (!Array.isArray(b.tools)||b.tools.some(t=>t?.type!=='function'||!t.function?.name))) return 'tools'
  for(const key of ['functions','function_call','audio','prediction','modalities']) if(b[key]!=null) return key
  if(b.stop!=null && !(Array.isArray(b.stop)&&!b.stop.length)) return 'stop'
  for(const m of b.messages) {
    if(!['system','developer','assistant','user','tool'].includes(m?.role) || m.function_call) return 'messages'
    if(m.role==='tool' && !m.tool_call_id) return 'tool_call_id'
    if(m.tool_calls!=null && (!Array.isArray(m.tool_calls)||m.tool_calls.some(t=>!t?.id||!t.function?.name))) return 'tool_calls'
  }
}

export function createGateway({upstream=fetch,config=settings}={}) {
  return http.createServer(async (req,res)=>{
    const stop=new AbortController()
    stats.active++
    res.on('close',()=>{stats.active--;stop.abort()})
    try {
      const host=req.headers.host?.toLowerCase()
      const localPort=req.socket.localPort
      if(!['127.0.0.1:'+localPort,'localhost:'+localPort].includes(host)) return fail(res,403,'Invalid local host')
      const origin=req.headers.origin
      if(origin!==undefined) {
        if(!config.allowedOrigins.includes(origin)) return fail(res,403,'Origin not allowed')
        res.setHeader('Access-Control-Allow-Origin',origin)
        res.setHeader('Vary','Origin')
        res.setHeader('Access-Control-Expose-Headers',responseHeaders.join(', '))
        if(req.method==='OPTIONS') {
          res.writeHead(204,{'Access-Control-Allow-Methods':'GET, POST','Access-Control-Allow-Headers':'*,'+requestHeaders.join(', ')})
          return res.end()
        }
      }
      if(req.method==='GET' && req.url==='/health') return json(res,200,{...stats,active:stats.active-1})
      const target=route(req.url,req.method)
      if(!target) return fail(res,404,'Unsupported endpoint')
      const authorization=req.headers.authorization
      if(!/^Bearer \S+$/i.test(authorization)) return fail(res,401,'Missing API key')
      const headers={}
      for(const name of requestHeaders) if(req.headers[name]) headers[name]=req.headers[name]
      let path=target.endpoint,body,chat,scope
      if(req.method==='POST') {
        const chunks=[]
        let size=0
        for await(const c of req) {
          if((size+=c.length)>64*1024*1024) return fail(res,413,'Request too large')
          chunks.push(c)
        }
        body=Buffer.concat(chunks)
        headers['content-type']??='application/json'
        if(path==='/chat/completions' && target.mode!=='direct') {
          let b
          try { b=JSON.parse(body) } catch { return fail(res,400,'Invalid JSON') }
          if(typeof b?.model!=='string'||!b.model.trim()) return fail(res,400,'Missing model','model')
          const matched=config.convertModels.some(m=>m.endsWith('*')?b.model.startsWith(m.slice(0,-1)):m===b.model)
          if(target.mode==='convert'||matched) {
            const invalid=validate(b)
            if(invalid) return fail(res,400,'Unsupported or invalid conversion parameter: '+invalid,invalid)
            scope=hash(JSON.stringify([authorization,headers['openai-project'],headers['openai-organization'],b.model]))
            chat=b
            path='/responses'
            try { body=JSON.stringify(convert(b,scope)) }
            catch { return fail(res,400,'Unsupported message content','messages') }
            stats.converted++
            if(b.messages.some(m=>m.role==='tool')) stats.toolResults++
          }
        }
      }
      if(!chat) stats.forwarded++
      const up=await upstream(api+path+target.query,{method:req.method,headers,body,redirect:'error',
        signal:AbortSignal.any([stop.signal,AbortSignal.timeout(300000)])})
      stats.lastStatus=up.status
      for(const name of responseHeaders) if(up.headers.has(name)) res.setHeader(name,up.headers.get(name))
      if(chat && up.ok) return await translate(up,res,chat,scope)
      res.writeHead(up.status,{'Content-Type':up.headers.get('content-type')??'application/json','Cache-Control':'no-store'})
      if(up.body) await pipeline(Readable.fromWeb(up.body),res)
      else res.end()
    } catch {
      if(res.destroyed) return
      const message='OpenAI gateway: request or stream failed'
      if(res.headersSent) res.end('data: '+JSON.stringify({error:{message}})+'\n\n')
      else fail(res,502,message)
    }
  })
}
if(import.meta.url===pathToFileURL(process.argv[1]).href) createGateway().listen(port,'127.0.0.1')
