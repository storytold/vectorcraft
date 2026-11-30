param([int] $AppProcessId, [string] $Filename)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$ae = [System.Windows.Automation.AutomationElement]
$scope = [System.Windows.Automation.TreeScope]
$cond = [System.Windows.Automation.PropertyCondition]::new($ae::ProcessIdProperty, $AppProcessId)
$stop = [datetime]::UtcNow.AddSeconds(40)
do {
    $top = $ae::RootElement.FindAll($scope::Children, $cond)
    foreach ($window in $top) {
        if ($window.Current.ClassName -ne '#32770') { continue }
        $save = $window.FindFirst($scope::Descendants, [System.Windows.Automation.PropertyCondition]::new($ae::AutomationIdProperty, '1'))
        if (!$save -or $save.Current.ControlType -ne [System.Windows.Automation.ControlType]::Button) { continue }
        $edits = $window.FindAll($scope::Descendants, [System.Windows.Automation.PropertyCondition]::new($ae::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit))
        $field = $edits | Where-Object { $_.Current.AutomationId -eq '1001' -or $_.Current.Name -like 'File name*' } | Select-Object -First 1
        if (!$field) { continue }
        $field.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Filename)
        Write-Host "Native picker '$($window.Current.Name)', confirmed '$Filename' with '$($save.Current.Name)'."
        $save.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        exit 0
    }
    Start-Sleep -Milliseconds 200
} until ([datetime]::UtcNow -gt $stop)
throw "No native file-name control in a dialog owned by process $AppProcessId."
