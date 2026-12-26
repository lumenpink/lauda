//! A política de cada casca como dado nomeado (spec de
//! implementação do lauda#273, decisão 2; spec de desenho,
//! §9–§11): o que cada embalagem pode prometer sobre credencial,
//! armazenamento e device é função pura deste módulo — nenhuma
//! superfície inventa promessa por conta própria.

/// As embalagens deste ticket (a aba do Lauda é a casca do
/// lauda#272 e não se redefine aqui).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Casca {
    /// Cliente autônomo: página própria, origem do Cochicho, PWA.
    Autonoma,
    /// Embutido in-page: bundle montado na página do anfitrião.
    EmbutidoInPage,
    /// Embutido iframe: página da origem do Cochicho embutida na
    /// página do anfitrião.
    EmbutidoIframe,
}

/// O modo de cifra em uso (spec de desenho, §4.2 e §10): quem
/// cifra muda o texto de confiança, nunca a forma do produto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModoBackend {
    /// O device OMEMO é o próprio navegador.
    Direto,
    /// Quem cifra é o Sereno.
    Sereno,
}

/// O que a plataforma entrega pro armazenamento da origem do
/// Cochicho num contexto de iframe (o fato medido pelo estudo do
/// lauda#273; em contexto de primeira parte, vale
/// [`ContextoIframe::PrimeiraParte`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextoIframe {
    /// A página do Cochicho é a de topo (ou o navegador não
    /// particiona): o armazenamento é o da origem, sem partição.
    PrimeiraParte,
    /// Iframe de terceiro sem concessão da Storage Access API: o
    /// armazenamento é particionado por (site anfitrião × origem).
    TerceiroSemConcessao,
    /// Iframe de terceiro com a concessão dada pela usuária: o
    /// armazenamento é o da origem, sem partição.
    TerceiroComConcessao,
}

/// A promessa de device que a casca pode fazer sem mentir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromessaDevice {
    /// Um device só, na origem do Cochicho.
    UmDevice,
    /// Um device por site anfitrião.
    UmDevicePorAnfitriao,
}

/// O padrão de persistência de credencial da casca (spec de
/// desenho, §11.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoliticaCredencial {
    /// Não persistir: a cada abertura, a credencial se obtém de
    /// novo (injeção ou login).
    NaoPersistir,
    /// A casca declara o seu padrão (sessão injetada ou login
    /// lembrado) — só vale nas origens dela.
    DeclaradaPelaCasca,
}

/// Quando a casca pede armazenamento persistente
/// (`navigator.storage.persist()`; spec de desenho, §8.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoliticaArmazenamento {
    /// Na abertura da casca.
    PedirNaAbertura,
    /// Só depois da concessão da Storage Access API — pedir antes
    /// grava a promessa na partição, não na origem.
    PedirAposConcessao,
    /// A casca não pede: a origem é do anfitrião, a decisão é dele.
    NaoPedir,
}

impl Casca {
    /// O padrão de persistência de credencial desta casca.
    pub fn politica_credencial(&self) -> PoliticaCredencial {
        unimplemented!()
    }

    /// Quando esta casca pede armazenamento persistente.
    pub fn politica_armazenamento(&self) -> PoliticaArmazenamento {
        unimplemented!()
    }

    /// A promessa de device desta casca no contexto dado.
    pub fn promessa_device(&self, contexto: ContextoIframe) -> PromessaDevice {
        let _ = contexto;
        unimplemented!()
    }
}

/// O texto do modelo de confiança que a superfície desta casca
/// exibe no modo dado (spec de desenho, §10): declarado, nunca
/// escondido.
pub fn texto_confianca(casca: Casca, modo: ModoBackend) -> &'static str {
    let _ = (casca, modo);
    unimplemented!()
}

/// A declaração de armazenamento que a superfície desta casca
/// exibe no contexto dado: de onde o device vive, dito em voz
/// alta (spec de desenho, §9 com o veredito do estudo).
pub fn declaracao_armazenamento(casca: Casca, contexto: ContextoIframe) -> &'static str {
    let _ = (casca, contexto);
    unimplemented!()
}
