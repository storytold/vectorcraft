<#
.SYNOPSIS
This script raises the Windows commit limit without a restart.

.DESCRIPTION
The script creates or extends pagefile.sys on the workspace drive. It uses the
system drive when GITHUB_WORKSPACE is unset. The initial size is 16 GB and the
maximum is 32 GB.
#>

$ErrorActionPreference = 'Stop'

function Get-CommitLimitGB {
    $os = Get-CimInstance -ClassName Win32_OperatingSystem -Property TotalVirtualMemorySize
    return $os.TotalVirtualMemorySize / 1MB
}

try {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public static class WindowsPagingFile
{
    private const uint TokenAdjustPrivileges = 0x20;
    private const uint SePrivilegeEnabled = 0x02;

    [StructLayout(LayoutKind.Sequential)]
    private struct Luid
    {
        public uint LowPart;
        public int HighPart;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct TokenPrivileges
    {
        public uint Count;
        public Luid Luid;
        public uint Attributes;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct UnicodeString
    {
        public ushort Length;
        public ushort MaximumLength;
        public IntPtr Buffer;
    }

    [DllImport("kernel32.dll")]
    private static extern IntPtr GetCurrentProcess();

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool OpenProcessToken(IntPtr process, uint access, out SafeAccessTokenHandle token);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool LookupPrivilegeValue(string system, string name, out Luid luid);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool AdjustTokenPrivileges(SafeAccessTokenHandle token, bool disableAll,
        ref TokenPrivileges state, uint bufferLength, IntPtr previousState, IntPtr returnLength);

    [DllImport("ntdll.dll")]
    private static extern int NtCreatePagingFile(ref UnicodeString path, ref long minimumSize,
        ref long maximumSize, uint priority);

    public static int CreateOrExtend(string path, long minimumSize, long maximumSize)
    {
        bool opened = OpenProcessToken(GetCurrentProcess(), TokenAdjustPrivileges, out var token);
        int openError = Marshal.GetLastWin32Error();
        using (token)
        {
            if (!opened)
                throw new Win32Exception(openError, $"OpenProcessToken failed (Win32 error {openError}).");

            if (!LookupPrivilegeValue(null, "SeCreatePagefilePrivilege", out var luid))
            {
                int error = Marshal.GetLastWin32Error();
                throw new Win32Exception(error, $"LookupPrivilegeValue failed (Win32 error {error}).");
            }

            var state = new TokenPrivileges { Count = 1, Luid = luid, Attributes = SePrivilegeEnabled };
            bool adjusted = AdjustTokenPrivileges(token, false, ref state, 0, IntPtr.Zero, IntPtr.Zero);
            int adjustError = Marshal.GetLastWin32Error();
            if (!adjusted || adjustError != 0)
                throw new Win32Exception(adjustError,
                    $"Could not enable SeCreatePagefilePrivilege (Win32 error {adjustError}).");
        }

        IntPtr buffer = Marshal.StringToHGlobalUni(path);
        try
        {
            var name = new UnicodeString
            {
                Length = (ushort)(path.Length * sizeof(char)),
                MaximumLength = (ushort)((path.Length + 1) * sizeof(char)),
                Buffer = buffer
            };
            return NtCreatePagingFile(ref name, ref minimumSize, ref maximumSize, 0);
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }
}
'@

    $drive = $env:SystemDrive
    if ($env:GITHUB_WORKSPACE) {
        $drive = [IO.Path]::GetPathRoot($env:GITHUB_WORKSPACE).TrimEnd([char[]]'\/')
    }
    if ($drive -notmatch '^[A-Z]:$') {
        throw 'The paging file path requires a Windows drive letter.'
    }
    $path = "\??\$drive\pagefile.sys"

    Write-Host ('Commit limit before: {0:F2} GB' -f (Get-CommitLimitGB))
    $status = [WindowsPagingFile]::CreateOrExtend($path, 16GB, 32GB)
    if ($status -lt 0) {
        Write-Host ('::warning::NtCreatePagingFile failed for {0} with NTSTATUS 0x{1:X8}.' -f $path, $status)
    }
    $after = Get-CommitLimitGB
    Write-Host ('Commit limit after: {0:F2} GB' -f $after)
    if ($status -lt 0) {
        exit 1
    }
    if ($after -lt 24) {
        throw 'The commit limit is below 24 GB.'
    }
}
catch {
    Write-Host "::warning::$($_.Exception.Message)"
    exit 1
}
