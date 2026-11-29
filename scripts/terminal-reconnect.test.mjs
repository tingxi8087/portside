import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';
const code=ts.transpileModule(readFileSync(new URL('../src/components/TerminalPane/index.tsx',import.meta.url),'utf8'),{
  compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022,jsx:ts.JsxEmit.ReactJSX},
}).outputText;
function render({state='error',serverId='server',reconnecting=false}={}){
  const session={id:'session',name:'fixture',serverId,directory:'~',running:state==='ready'};
  const calls=[];
  const components=new Proxy({},{get:(_,key)=>key});
  const jsx=(type,props)=>({type,props});
  const exports={};
  vm.runInNewContext(code,{exports,require:name=>{
    if(name==='react/jsx-runtime')return {jsx,jsxs:jsx,Fragment:'Fragment'};
    if(name==='react')return {useEffect:()=>{},useRef:value=>({current:value}),useState:value=>[
      value&&typeof value==='object'?{session:{detail:'连接无响应',state}}:value,()=>{}]};
    if(name==='@/store/workspace')return {useWorkspace:()=>({settings:{},setActiveSession(){},updateSession(){},closeSession(){}})};
    if(name==='paper-ink')return {...components,App:{useApp:()=>({modal:{},message:{}})}};
    if(name==='@/components/UI'||name==='paper-ink/icons')return components;
    if(name==='@/hooks/usePageSearch')return {usePageSearch:()=>()=>{}};
    if(name==='@/services/terminal')return {localTerminalTransport:{},terminalError:String};
    if(name==='./runtime')return {getRuntime:()=>{throw Error('render must not start another terminal')}};
    if(name==='./ShortcutHelp')return {default:'ShortcutHelp'};
    if(name.endsWith('.css'))return {};
    throw Error(`Unexpected import ${name}`);
  }});
  const tree=exports.default({sessions:[session],activeId:'session',reconnecting,onReconnect:value=>calls.push(value)});
  function find(node){
    if(!node||typeof node!=='object')return;
    if(node.type==='Button'&&node.props.children==='重新连接')return node;
    for(const child of [node.props?.children].flat(Infinity)){const result=find(child);if(result)return result;}
  }
  return {button:find(tree),session,calls};
}
test('SSH failed and exited sessions expose a reconnect action for the same target',()=>{
  for(const state of ['error','exited']){
    const {button,session,calls}=render({state});assert.ok(button);
    button.props.onClick();assert.equal(calls[0],session);
  }
});
test('ready/connecting SSH and local terminals do not expose reconnect',()=>{
  for(const state of ['ready','connecting'])assert.equal(render({state}).button,undefined);
  assert.equal(render({serverId:null}).button,undefined);
});
test('a pending reconnect disables duplicate clicks and displays loading',()=>{
  const {button}=render({reconnecting:true});assert.equal(button.props.disabled,true);assert.equal(button.props.loading,true);
});
