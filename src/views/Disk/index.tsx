import { useRef, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { App } from 'paper-ink';
import { IconArrowUpRight, IconCopy, IconFile, IconFolder } from 'paper-ink/icons';
import ResizableWorkspace from '@/components/ResizableWorkspace';
import { Button, Empty, IconAction } from '@/components/UI';
import { disk, type DiskEntry, type DiskProgress, type Listing } from '@/services/disk';
import { writeClipboard } from '@/services/clipboard';
import Treemap, { bytes } from './Treemap';
import './style.less';

type Crumb = {id:number;name:string};
export default function Disk() {
  const {message}=App.useApp();
  const [root,setRoot]=useState('~');
  const [job,setJob]=useState('');
  const [busy,setBusy]=useState(false);
  const [stopping,setStopping]=useState(false);
  const [progress,setProgress]=useState<DiskProgress>();
  const [listing,setListing]=useState<Listing>();
  const [trail,setTrail]=useState<Crumb[]>([]);
  const [selected,setSelected]=useState<DiskEntry>();
  const [notice,setNotice]=useState('');
  const active=useRef('');
  const navigation=useRef(0);
  const [loading,setLoading]=useState(false);
  const error=(cause:unknown)=>message.error(String(cause));
  const pick=async()=>{
    try {
      const path=await disk.pick();
      if(!path || path===root)return;
      navigation.current++;setLoading(false);setRoot(path);setListing(undefined);setSelected(undefined);setTrail([]);setProgress(undefined);setJob('');setNotice('');
    } catch(cause){error(cause)}
  };
  const start=async()=>{
    if(active.current)return;
    const id=crypto.randomUUID();
    active.current=id;navigation.current++;setLoading(false);setBusy(true);setStopping(false);setNotice('');
    setProgress({files:0,bytes:0,skipped:0});
    try{
      const result=await disk.scan(id,root,value=>{if(active.current===id)setProgress(value)});
      const view=await disk.list(id,0);
      setJob(id);setListing(view);setSelected(undefined);setProgress(result);
      setTrail([{id:0,name:root}]);
      setNotice(`${result.files.toLocaleString()} 个文件 · ${bytes(result.bytes)}${result.skipped?` · 部分结果，跳过 ${result.skipped} 项`:''}`);
    }catch(cause){setNotice(String(cause))}
    finally{active.current='';setBusy(false);setStopping(false)}
  };
  const stop=async()=>{
    setStopping(true);
    try{await disk.stop(active.current)}catch(cause){setStopping(false);error(cause)}
  };
  const browse=async(next:Crumb[],offset=0)=>{
    const request=++navigation.current;
    setLoading(true);
    try{
      const view=await disk.list(job,next[next.length-1].id,offset);
      if(request!==navigation.current)return;
      setListing(last=>offset&&last?{...view,entries:[...last.entries,...view.entries]}:view);
      if(!offset){setTrail(next);setSelected(undefined)}
    } catch(cause){if(request===navigation.current)error(cause)}
    finally{if(request===navigation.current)setLoading(false)}
  };
  const open=(entry:DiskEntry)=>{
    if(entry.directory)void browse([...trail,entry]);
    else setSelected(entry);
  };
  const ready=isTauri();
  const currentPath=selected&&listing?`${listing.path.replace(/\/$/,'')}/${selected.name}`:listing?.path;
  return <div className="page disk-page">
    <div className="toolbar"><Button size="small" icon={<IconFolder size={15}/>} disabled={busy||!ready} onClick={()=>void pick()}>选择目录</Button>
      <Button size="small" disabled={!ready||stopping} onClick={()=>void (busy?stop():start())}>{busy?(stopping?'正在停止…':'停止扫描'):listing?'重新扫描':'扫描'}</Button>
      <span className="disk-root mono" title={root}>{root}</span>
    </div>
    <ResizableWorkspace label="容量排行" sidebar={<aside className="disk-ranking">
      <header><strong>容量排行</strong><small>{!busy&&listing?`${listing.count} 项`:''}</small></header>
      {!busy&&listing&&<div className="disk-rows">{listing.entries.map(entry=><button key={entry.id} className={selected?.id===entry.id?'is-selected':''} onClick={()=>open(entry)} title={entry.name}>
        {entry.directory?<IconFolder size={14}/>:<IconFile size={14}/>}<span>{entry.name}</span><small>{bytes(entry.size)}</small><small>{listing.size?(100*entry.size/listing.size).toFixed(1):0}%</small>
      </button>)}{listing.entries.length<listing.count&&<Button size="small" type="text" disabled={loading} onClick={()=>void browse(trail,listing.entries.length)}>显示更多</Button>}</div>}
    </aside>}>
      <div className="disk-body">
        {busy?<Empty icon={<IconFolder/>} title="正在扫描…" description={`${progress?.files.toLocaleString()??0} 个文件 · ${bytes(progress?.bytes??0)}`}/>:
          listing?<><nav aria-label="目录路径">{trail.map((item,i)=><Button type="text" size="small" key={item.id} title={item.name} disabled={i===trail.length-1} onClick={()=>void browse(trail.slice(0,i+1))}>{item.name}</Button>)}</nav>
          {listing.size>0?<Treemap entries={listing.entries} total={listing.size} selected={selected?.id} onOpen={open}/>:<Empty icon={<IconFolder/>} title="没有已统计的占用空间" description={listing.count?'可在右侧浏览项目。':'此目录没有可显示的项目。'}/>}
          <footer><span title={currentPath}>{currentPath}</span>
          <IconAction label="复制路径" icon={<IconCopy size={14}/>} onClick={()=>void writeClipboard(currentPath!).catch(error)}/>
          <IconAction label="在 Finder 中显示" icon={<IconArrowUpRight size={15}/>} onClick={()=>void disk.reveal(job,selected?.id??trail[trail.length-1].id).catch(error)}/></footer></>:
          <Empty icon={<IconFolder/>} title="分析本地目录" description={ready?'选择目录后点「扫描」，查看文件和子目录的空间占用。':'请在桌面应用中扫描本地目录。'}/>}
        {!busy&&notice&&<div className="disk-notice" role="status">{notice}</div>}
      </div>
    </ResizableWorkspace>
  </div>;
}
