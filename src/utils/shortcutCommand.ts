import type { Shortcut } from '@/data/demo';
export const quoteShellArgument=(value:string)=>"'"+value.replace(/'/g,"'\\''")+"'";
// Keep arbitrary multi-line commands under the successful cd branch.
export function shortcutCommand(shortcut:Pick<Shortcut,'directory'|'command'>){
  const path=shortcut.directory.trim();
  if(!path)return shortcut.command+'\r';
  const directory=path==='~'?'"$HOME"':path.startsWith('~/')?'"$HOME"/'+quoteShellArgument(path.slice(2)):quoteShellArgument(path);
  return `cd -- ${directory} && eval ${quoteShellArgument(shortcut.command)}\r`;
}
