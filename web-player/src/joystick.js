// The arrow keys and Space as a joystick in control port 2, for the two
// families whose games expect one. Port 2 is the number printed on both
// machines; see decisions/joystick-port-numbering.md.
const stick={ArrowUp:'up',ArrowDown:'down',ArrowLeft:'left',ArrowRight:'right',Space:'fire'};
const families={
  // The Amiga's keyboard and joystick are separate, so these keys can do both
  // jobs. It starts on because nothing is lost.
  'commodore-amiga':{keepKeys:true,startsOn:true,hint:'Joystick in port 2: the arrow keys steer and Space fires. They still type too.'},
  // Port 2 shares its wiring with the C64 keyboard, so pressing both at once
  // would corrupt each. It starts off because people type BASIC here.
  'commodore-c64':{keepKeys:false,startsOn:false,hint:'Joystick in port 2: the arrow keys steer and Space fires. Turn it off to type with them.'},
};
export const joystickFor=family=>families[family];
// The input events for a key: the joystick's, the keyboard's or both.
export function withJoystick(code,joystick,on,keys) {
  const name=on && joystick ? stick[code] : undefined;
  if(!name)return keys;
  return [['joystick',name],...(joystick.keepKeys ? keys : [])];
}
