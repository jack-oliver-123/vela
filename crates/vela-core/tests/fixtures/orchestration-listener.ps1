$ErrorActionPreference = 'Stop'
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, [int]$env:ADE_PROBE_PORT)
$listener.Start()
try {
    while ($true) {
        $client = $listener.AcceptTcpClient()
        try {
            $client.ReceiveTimeout = 2000
            $stream = $client.GetStream()
            if ($stream.ReadByte() -eq -1) {
                $value = @{ task = $env:VELA_TASK_ID; path = (Get-Location).Path } | ConvertTo-Json -Compress
                $buffer = [Text.Encoding]::UTF8.GetBytes($value + "`n")
                $stream.Write($buffer, 0, $buffer.Length)
            }
        } catch [IO.IOException] {
            # A readiness probe that disconnects early does not stop the listener.
        } finally {
            $client.Dispose()
        }
    }
} finally {
    $listener.Stop()
}
