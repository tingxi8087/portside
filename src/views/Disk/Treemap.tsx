import { useEffect, useRef, useState } from 'react';
import type { DiskEntry } from '@/services/disk';

export function bytes(value:number) {
  const units=['B','KB','MB','GB','TB','PB'];
  let unit=0;
  while(value>=1000 && unit<units.length-1){value/=1000;unit++}
  return `${Number(value.toFixed(unit ? 1 : 0))} ${units[unit]}`;
}

type Box = {x:number;y:number;w:number;h:number};
// Split along the longer edge, keeping area proportional to disk usage.
export function layout(items:DiskEntry[], box:Box): (Box & {entry:DiskEntry})[] {
  if (!items.length) return [];
  if (items.length===1) return [{...box,entry:items[0]}];
  const total=items.reduce((sum,entry)=>sum+entry.size,0);
  let cut=1, weight=items[0].size;
  while(cut<items.length-1 && weight+items[cut].size/2<total/2) weight+=items[cut++].size;
  const ratio=weight/total;
  const {x,y,w,h}=box;
  const horizontal=w>=h;
  return [
    ...layout(items.slice(0,cut),horizontal?{x,y,w:w*ratio,h}:{x,y,w,h:h*ratio}),
    ...layout(items.slice(cut),horizontal?{x:x+w*ratio,y,w:w*(1-ratio),h}:{x,y:y+h*ratio,w,h:h*(1-ratio)}),
  ];
}

export default function Treemap({entries,total,selected,onOpen}:{entries:DiskEntry[];total:number;selected?:number;onOpen:(entry:DiskEntry)=>void}) {
  const ref=useRef<HTMLDivElement>(null);
  const [size,setSize]=useState({w:0,h:0});
  useEffect(()=>{
    const observer=new ResizeObserver(([{contentRect}])=>setSize({w:contentRect.width,h:contentRect.height}));
    observer.observe(ref.current!);
    return ()=>observer.disconnect();
  },[]);
  const items=entries.slice(0,48).filter(entry=>entry.size>0);
  const rest=total-items.reduce((sum,entry)=>sum+entry.size,0);
  if(rest>0) items.push({id:-1,name:'其他项目',directory:false,size:rest});
  return <div className="disk-map" ref={ref} aria-label="空间占用矩形图">
    {layout(items,{x:0,y:0,...size}).map(({entry,x,y,w,h},index)=>{
      const title=`${entry.name} · ${bytes(entry.size)}`;
      return <button key={entry.id} disabled={entry.id<0} aria-label={title} title={title}
        className={selected===entry.id?'is-selected':''} style={{left:x,top:y,width:w,height:h,background:`color-mix(in srgb,var(--text) ${8+(index%5)*4}%,var(--bg))`}}
        onClick={()=>onOpen(entry)}>{w>55&&h>25&&<strong>{entry.name}</strong>}{w>60&&h>44&&<small>{bytes(entry.size)}</small>}</button>;
    })}
  </div>;
}
