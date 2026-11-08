# Bakım Araçları

Bu klasördeki dosyalar uygulamanın normal çalışması sırasında yüklenmez.

- `i18n/seed_machine_draft.py`: dil kataloglarındaki boş girdileri gözden geçirilmek
  üzere makine çevirisi taslağıyla doldurur (`pip install deep-translator`).
- `i18n/toast-translations.json`: bildirim metinlerinin eski çeviri kaynağı.

Derleme, test, i18n denetimi ve ağ teşhisi `cargo xtask` komutlarıdır
(bkz. kök dizindeki README.md).
