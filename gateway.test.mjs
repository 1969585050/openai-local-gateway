import {createGateway} from './bridge.mjs'
import assert from 'node:assert/strict'
import {once} from 'node:events'

const calls=[]
const config={convertModels:['gpt-6.3-astra','test-*'],allowedOrigins:['http://localhost:8080']}
const server=createGateway({config,upstream:async(url,options)=>{
  const body=options.body && JSON.parse(options.body)
  calls.push({url,headers:options.headers,body})
  if(body?.model==='test-error') return Response.json({error:{message:'Rate limited'}},{status:429,headers:{'retry-after':'10'}})
  if(!url.endsWith('/responses')||!body?.input?.[0]?.role) return Response.json({url,body})
  const response={status:'completed',output:[{type:'message',content:[{type:'output_text',text:'模拟回复'}]}],
    usage:{input_tokens:3,output_tokens:4,total_tokens:7}}
  if(!body.stream) return Response.json(response)
  return new Response('data: '+JSON.stringify({type:'response.completed',response})+'\n\n')
}})
server.listen(0,'127.0.0.1')
await once(server,'listening')
const base='http://127.0.0.1:'+server.address().port
const headers={authorization:'Bearer test-A','content-type':'application/json'}
const chat={model:'example',messages:[{role:'user',content:'hi'}],max_tokens:50}
const send=(path,b=chat,h=headers)=>fetch(base+path,{method:'POST',headers:h,body:JSON.stringify(b)})
try {
  for(const path of ['/v1/models','/direct/v1/models','/convert/v1/models/example','/models/']) {
    const r=await fetch(base+path,{headers})
    assert.equal(r.status,200)
    assert.match((await r.json()).url,/^https:\/\/api.openai.com\/v1\/models/)
  }
  assert.equal((await fetch(base+'/v1/models')).status,401)
  assert.equal((await fetch(base+'/health',{headers:{origin:'https://invalid.example'}})).status,403)
  const pre=await fetch(base+'/v1/chat/completions',{method:'OPTIONS',headers:{origin:config.allowedOrigins[0]}})
  assert.equal(pre.status,204)
  assert.equal(pre.headers.get('access-control-allow-origin'),config.allowedOrigins[0])
  assert.equal((await send('/v1/unknown')).status,404)
  assert.equal((await send('/v1/chat/completions',null)).status,400)
  assert.equal((await send('/convert/v1/chat/completions',{...chat,n:2})).status,400)
  const normal=await send('/v1/chat/completions')
  assert.deepEqual((await normal.json()).body,chat)
  const astra={...chat,model:'gpt-6.3-astra',reasoning_effort:'none'}
  await send('/direct/v1/chat/completions',astra)
  assert.deepEqual(calls.at(-1).body,astra)
  const [a,b]=await Promise.all([send('/v1/chat/completions',astra),
    send('/convert/v1/chat/completions',chat,{...headers,authorization:'Bearer test-B','openai-project':'project-B'})])
  assert.equal((await a.json()).choices[0].message.content,'模拟回复')
  assert.equal((await b.json()).usage.total_tokens,7)
  const first=calls.find(c=>c.body?.reasoning)
  assert.equal(first.headers.authorization,'Bearer test-A')
  assert.equal(first.body.reasoning.effort,'low')
  const second=calls.find(c=>c.headers['openai-project']==='project-B')
  assert.equal(second.headers.authorization,'Bearer test-B')
  assert.equal(second.body.reasoning,undefined)
  assert.equal(second.body.max_output_tokens,50)
  const s=await send('/chat/completions',{...chat,model:'test-stream',stream:true,stream_options:{include_usage:true}})
  const lines=(await s.text()).trim().split('\n\n')
  assert.equal(lines.pop(),'data: [DONE]')
  const last=JSON.parse(lines.pop().slice(6))
  assert.deepEqual(last.choices,[])
  assert.equal(last.usage.total_tokens,7)
  const err=await send('/v1/chat/completions',{...chat,model:'test-error'})
  assert.equal(err.status,429)
  assert.equal(err.headers.get('retry-after'),'10')
  assert.equal((await err.json()).error.message,'Rate limited')
  for(const path of ['/v1/responses','/v1/embeddings']) {
    const raw={model:'example',input:'sample'}
    assert.deepEqual((await (await send(path,raw)).json()).body,raw)
  }
  console.log('PASS: HTTP routes, configuration, authentication, origins, concurrency, usage, passthrough and errors')
} finally {
  server.close()
  server.closeAllConnections()
}
