# Read only the project's public stable release. No GitHub credential is needed.
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=New-Object System.Text.UTF8Encoding($false)
Add-Type -AssemblyName System.Net.Http
$handler=New-Object System.Net.Http.HttpClientHandler
$handler.AllowAutoRedirect=$false
$handler.UseDefaultCredentials=$false
$handler.UseCookies=$false
$client=New-Object System.Net.Http.HttpClient($handler)
$client.DefaultRequestHeaders.UserAgent.ParseAdd('securecrt-mcp-release-check/1.0')
$client.Timeout=[TimeSpan]::FromSeconds(60)
function Fetch([Uri]$uri,[int]$limit) {
    for ($count=0;$count -le 4;$count++) {
        if ($uri.Scheme -ne 'https' -or $uri.Port -ne 443 -or $uri.UserInfo -or
            $uri.Host -notin @('api.github.com','github.com','release-assets.githubusercontent.com','objects.githubusercontent.com')) {
            throw 'Unexpected release download location'
        }
        $reply=$client.GetAsync($uri,[Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        try {
            if ([int]$reply.StatusCode -in @(301,302,303,307,308)) {
                $uri=New-Object Uri($uri,$reply.Headers.Location)
                continue
            }
            if ($reply.StatusCode -ne 200) {throw ('GitHub HTTP ' + [int]$reply.StatusCode)}
            $reply.Content.LoadIntoBufferAsync($limit).GetAwaiter().GetResult() | Out-Null
            return ,$reply.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()
        } finally {$reply.Dispose()}
    }
    throw 'Too many release redirects'
}
function Digest([byte[]]$data) {
    $hasher=[Security.Cryptography.SHA256]::Create()
    try {return [BitConverter]::ToString($hasher.ComputeHash($data)).Replace('-','').ToLowerInvariant()}
    finally {$hasher.Dispose()}
}
function Asset($release,[string]$name,[int]$limit) {
    $items=@($release.assets | Where-Object {$_.name -ceq $name})
    if ($items.Count -ne 1 -or $items[0].state -ne 'uploaded' -or $items[0].digest -cnotmatch '^sha256:[a-f0-9]{64}$' -or
        $items[0].size -le 0 -or $items[0].size -gt $limit) { throw 'Missing, ambiguous, oversized or unverified GitHub asset' }
    return $items[0]
}
function Download($asset) {
    $bytes=Fetch ("https://github.com/seaworld008/securecrt-mcp/releases/download/"+$tag+"/"+$asset.name) $asset.size
    if ($bytes.Length -ne $asset.size -or ('sha256:'+(Digest $bytes)) -cne $asset.digest) {throw 'Release asset checksum mismatch'}
    return ,$bytes
}
try {
    $data=Fetch 'https://api.github.com/repos/seaworld008/securecrt-mcp/releases/latest' 1048576
    $release=[Text.Encoding]::UTF8.GetString($data) | ConvertFrom-Json
    $tag=$release.tag_name
    if ($tag -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+$' -or $release.draft -ne $false -or $release.prerelease -ne $false) {
        throw 'Expected a stable GitHub release'
    }
    $name="securecrt-mcp-"+$tag.Substring(1)+"-x86_64-pc-windows-msvc.zip"
    $zip=Asset $release $name 67108864
    $sums=Asset $release 'SHA256SUMS' 32768
    $result=[ordered]@{tag=$tag;asset=$name;sha256=$zip.digest.Substring(7)}
    if ($env:MCP_DOWNLOAD_FILE) {
        if ($tag -cne $env:MCP_EXPECT_TAG) {throw 'Latest tag changed while checking the release'}
        $checks=[Text.Encoding]::ASCII.GetString((Download $sums))
        $pattern='(?m)^([a-f0-9]{64})  '+[Regex]::Escape($name)+'\r?$'
        $matchesFound=[Regex]::Matches($checks,$pattern)
        if ($matchesFound.Count -ne 1 -or $matchesFound[0].Groups[1].Value -cne $result.sha256) {throw 'SHA256SUMS disagrees with the release'}
        $archive=Download $zip
        Add-Type -AssemblyName System.IO.Compression
        $stream=New-Object IO.MemoryStream(,$archive)
        $reader=New-Object IO.Compression.ZipArchive($stream,[IO.Compression.ZipArchiveMode]::Read)
        try {
            $programs=@($reader.Entries | Where-Object {$_.FullName -ieq 'securecrt-mcp.exe'})
            if ($programs.Count -ne 1 -or $programs[0].FullName -cne 'securecrt-mcp.exe' -or
                $programs[0].Length -lt 1024 -or $programs[0].Length -gt 67108864) {throw 'Invalid Windows program member'}
            $src=$programs[0].Open()
            try {
                $out=[IO.File]::Open($env:MCP_DOWNLOAD_FILE,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
                try {
                    $buffer=New-Object byte[] 65536
                    while (($n=$src.Read($buffer,0,$buffer.Length)) -gt 0) {
                        if ($out.Length+$n -gt $programs[0].Length) {throw 'Oversized executable'}
                        $out.Write($buffer,0,$n)
                    }
                    if ($out.Length -ne $programs[0].Length) {throw 'Incomplete executable'}
                } finally {$out.Dispose()}
            } finally {$src.Dispose()}
        } finally {$reader.Dispose();$stream.Dispose()}
        $result.program=(Get-FileHash -LiteralPath $env:MCP_DOWNLOAD_FILE -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    [Console]::Write((ConvertTo-Json -InputObject $result -Compress))
} finally {$client.Dispose();$handler.Dispose()}
