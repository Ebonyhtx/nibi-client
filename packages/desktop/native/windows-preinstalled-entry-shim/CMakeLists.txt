cmake_minimum_required(VERSION 3.21)

cmake_policy(SET CMP0091 NEW)
project(nibi_preinstalled_entry_shim LANGUAGES C)

if(NOT DEFINED NIBI_SHIM_OUTPUT_DIR)
  message(FATAL_ERROR "Missing NIBI_SHIM_OUTPUT_DIR")
endif()

# 双编译器支持（NIBI 决策，规格见 docs/preinstalled-tools/windows-entry-shim.md）：
# - MSVC 在场走上游逐字语义（VS 生成器、静态 CRT、/guard:cf、/Brepro 确定性）；
# - MSVC 不在场（如只有 Build Tools 以外的环境）走 MinGW gcc 等价：-static 静态链
#   CRT（独立运行不依赖 VC++ 运行库；UCRT 本体由 Windows 10+ 自带）、-fcf-protection
#   对应 CFG、-frandom-seed + --build-id=none + 剥离符号近似 /Brepro 确定性——同一
#   源码两次构建的字节一致性以构建脚本实测为准，结果记录进 build.json。
if(MSVC)
  # 静态链接 C 运行库：shim 复制到预装 bin 目录后独立运行，不依赖目标机器的 VC++ 运行库。
  set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
  add_executable(nibi-preinstalled-entry-shim shim.c)
  target_compile_definitions(nibi-preinstalled-entry-shim PRIVATE UNICODE _UNICODE WIN32_LEAN_AND_MEAN)
  # /Brepro 去掉时间戳，同一源码产出相同字节；入口是否需要替换按 SHA-256 判断。
  target_compile_options(nibi-preinstalled-entry-shim PRIVATE /W4 /WX /utf-8 /guard:cf /Brepro)
  target_link_options(nibi-preinstalled-entry-shim PRIVATE /GUARD:CF /Brepro /SUBSYSTEM:CONSOLE)
elseif(CMAKE_C_COMPILER_ID MATCHES "GNU" AND CMAKE_SYSTEM_NAME STREQUAL "Windows")
  add_executable(nibi-preinstalled-entry-shim shim.c)
  target_compile_definitions(nibi-preinstalled-entry-shim PRIVATE
    UNICODE _UNICODE WIN32_LEAN_AND_MEAN
    # shim 用了 PROC_THREAD_ATTRIBUTE_JOB_LIST 等近代 API（目标 Windows 10+）；
    # MinGW 头文件按 _WIN32_WINNT 门槛声明，缺省值偏旧会裁掉声明。
    _WIN32_WINNT=0x0A00
  )
  target_compile_options(nibi-preinstalled-entry-shim PRIVATE
    -Wall -Wextra -Werror
    # 入口是 wmain（上游逐字）：MinGW 需要 -municode 才启用宽字符入口。
    -municode
    # 静态链全部运行库（CRT + libgcc + winpthreads）：产物不依赖任何外部 DLL 运行。
    -static
    # 控制 flow 防护（MSVC /guard:cf 的 gcc 等价；MinGW 后端覆盖度以编译器为准）。
    -fcf-protection
    # 固定随机种子：消除 gcc 在临时符号命名里引入的构建间差异（/Brepro 的近似）。
    -frandom-seed=nibi-preinstalled-entry-shim
  )
  target_link_options(nibi-preinstalled-entry-shim PRIVATE
    -municode
    -static
    -fcf-protection
    # 去 build-id（时间戳型）差异；PE 头 TimeDateStamp 由链接器按 SOURCE_DATE_EPOCH/0
    # 处理（binutils >= 2.36），构建脚本以两次连编 sha256 一致作为确定性验收。
    -Wl,--build-id=none
    # 链接期剥离符号：路径与调试信息不进入产物。
    -s
  )
else()
  message(FATAL_ERROR "NIBI preinstalled entry shim must be built with MSVC or MinGW gcc on Windows")
endif()

set_target_properties(nibi-preinstalled-entry-shim PROPERTIES
  RUNTIME_OUTPUT_DIRECTORY "${NIBI_SHIM_OUTPUT_DIR}"
  RUNTIME_OUTPUT_DIRECTORY_RELEASE "${NIBI_SHIM_OUTPUT_DIR}"
)
