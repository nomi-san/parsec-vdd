@rem Builds shaders\*.bin from shaders\mirror.hlsl with fxc from the Windows SDK,
@rem which must be on PATH, as in a Developer Command Prompt.
@cd /d "%~dp0shaders"
fxc mirror.hlsl /nologo /O3 /T vs_4_0 /E vs_mirror /Fo vs_mirror.bin
fxc mirror.hlsl /nologo /O3 /T ps_4_0 /E ps_mirror /Fo ps_mirror.bin
