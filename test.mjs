import {convert, translate} from './bridge.mjs'
import assert from 'node:assert/strict'
const b={model:'gpt-6.3-astra',messages:[{role:'user',content:'test'}],stream:true,tools:[{type:'function',function:{name:'example',parameters:{type:'object',properties:{}}}}],reasoning_effort:'none',temperature:1}
const req=convert(b,'test')
assert.equal(req.reasoning.effort,'low')
assert.equal(req.temperature,undefined)
assert.equal(req.tools[0].name,'example')
assert.equal(req.store,false)
let s=''
const res={writeHead(){},write(v){s+=v},end(v){s+=v}}
const response={status:'completed',output:[{type:'reasoning',encrypted_content:'test',summary:[]},{type:'function_call',call_id:'call_1',name:'example',arguments:'{}'}]}
const event=e=>'data: '+JSON.stringify(e)+'\r\n\r\n'
await translate(new Response(event({type:'response.completed',response})),res,b,'test')
const calls=JSON.parse(s.split('\n')[2].slice(6)).choices[0].delta.tool_calls
assert.equal(calls[0].id,'call_1')
assert.match(s,/"finish_reason":"tool_calls"/)
b.messages.push({role:'assistant',tool_calls:calls},{role:'tool',tool_call_id:'call_1',content:'ok'})
assert.deepEqual(convert(b,'test').input.map(i=>i.type),[undefined,'reasoning','function_call','function_call_output'])
assert.equal(convert(b,'other').input.length,3)
s=''
response.output=[{type:'message',content:[{type:'output_text',text:'你好'}]}]
const bytes=Buffer.from(event({type:'response.output_text.delta',delta:'你好'})+event({type:'response.completed',response}))
await translate(new Response(new ReadableStream({start(c){for(const byte of bytes)c.enqueue(Uint8Array.of(byte));c.close()}})),res,b,'test')
assert.equal(s.split('你好').length,2)
assert.match(s,/\[DONE\]/)
s=''
await translate(Response.json(response),res,{...b,stream:false},'test')
assert.equal(JSON.parse(s).choices[0].message.content,'你好')
console.log('PASS: tool roundtrip, isolation, fragmented UTF-8 SSE, non-streaming')
