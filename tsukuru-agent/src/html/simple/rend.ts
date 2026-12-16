(() => {
    const ipc = window.tsukuru
    const mainMenu = document.querySelector('#mainMenu') as HTMLDivElement
    
    let globalSettings
    const status = document.getElementById('workspace-status')
    const cancel = document.getElementById('workspace-cancel') as HTMLButtonElement
    const label = (ko: string, en: string) => globalSettings?.language === 'en' ? en : ko
    function working(busy: boolean) {
        document.querySelectorAll<HTMLButtonElement>('#mainMenu button:not(#workspace-cancel), .flags button')
            .forEach(button => button.disabled = busy)
        cancel.hidden = !busy
        cancel.disabled = false
    }
    cancel.onclick = () => {
        cancel.disabled = true
        status.textContent = label('취소 중…', 'Cancelling…')
        ipc.send('cancelOperation')
    }
    ipc.on('loading', (percent) => {
        if (!cancel.hidden && !cancel.disabled && Number.isFinite(percent)) {
            status.textContent = label('작업 중 ', 'Working ') + Math.round(percent) + '%'
        }
    })
    function resultLabel(result) {
        if (result.cancelled) return label('취소했습니다.', 'Cancelled.')
        if (!result.ok) return result.error.message
        const warnings = result.warnings ? label(' · 경고 ', ' · Warnings ') + result.warnings : ''
        return [result.format, label('완료', 'Done') + warnings, result.artifacts[0]].filter(Boolean).join(' · ')
    }
    document.querySelectorAll<HTMLButtonElement>('[data-workspace]').forEach(button => {
        button.onclick = async () => {
            working(true)
            status.textContent = label('폴더를 선택하세요.', 'Select a folder.')
            try {
                status.textContent = resultLabel(await ipc.invoke('workspaceOperation', button.dataset.workspace))
            } catch {
                status.textContent = label('작업을 시작할 수 없습니다.', 'Could not start the operation.')
            } finally {
                working(false)
            }
        }
    })
    
    ipc.on('getGlobalSettings', (tt) => {
        globalSettings = tt
        if(tt.language === 'en'){
            document.getElementById('lang-en').classList.add('btxSel')            
            globalThis.loadEn()
        }
        else{
            document.getElementById('lang-ko').classList.add('btxSel')
        }
        const tData = (globalSettings.themeData)
        let root = document.documentElement;
        for(const i in tData){
            root.style.setProperty(i,tData[i]);
        }
    })
    
    document.getElementById('icon1').onclick = () => {ipc.send('close')}
    document.getElementById('icon2').onclick = () => {ipc.send('minimize')}
    document.getElementById('gokupu').onclick = () => {ipc.send('changeURL', 'rpg')}
    document.getElementById('simpuru').onclick = () => {ipc.send('changeURL', 'wolf')}
    document.getElementById('lang-en').onclick = () => {ipc.send('changeLang', 'en')}
    document.getElementById('lang-ko').onclick = () => {ipc.send('changeLang', 'ko')}

    ipc.on('set_path', (tt) => {
        (document.getElementById(tt.type) as HTMLInputElement).value = tt.dir
        if(tt.type !== 'folder_input'){
            document.getElementById(tt.type).innerText = tt.dir
        }
    });
    mainMenu.style.display = 'block'

    ipc.on('alert_free', (tt) => {
        //@ts-ignore
        Swal.fire(tt)
    });
})()
