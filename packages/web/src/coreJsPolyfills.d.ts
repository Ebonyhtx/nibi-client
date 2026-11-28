// core-js 3.x 不随包发布类型声明；三个单项 polyfill 是纯副作用导入，
// 显式声明模块形状为 any，避免 nodenext 解析下的 TS2882。
declare module "core-js/stable/array/to-sorted";
declare module "core-js/stable/array/to-reversed";
declare module "core-js/stable/object/group-by";
