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
    /// Iframe de terceiro com a concessão dada pela usuária. O
    /// estudo mediu (bancada do #273): a concessão é de cookies
    /// — o balde do IndexedDB **não muda** com ela.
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
    /// A casca não pede: a origem é do anfitrião, a decisão é dele.
    NaoPedir,
}

impl Casca {
    /// O padrão de persistência de credencial desta casca.
    pub fn politica_credencial(&self) -> PoliticaCredencial {
        match self {
            // §11.5: nas origens dela, sessão injetada ou login
            // lembrado, como a casca declarar.
            Casca::Autonoma => PoliticaCredencial::DeclaradaPelaCasca,
            // §11.5: em origem de terceiro, credencial gravada é
            // credencial entregue ao anfitrião.
            Casca::EmbutidoInPage | Casca::EmbutidoIframe => PoliticaCredencial::NaoPersistir,
        }
    }

    /// Quando esta casca pede armazenamento persistente.
    pub fn politica_armazenamento(&self) -> PoliticaArmazenamento {
        match self {
            // §8.3: a autônoma pede na abertura.
            Casca::Autonoma => PoliticaArmazenamento::PedirNaAbertura,
            // No iframe, o device vive na partição desde a
            // abertura — a concessão não troca o balde (veredito
            // do estudo) — e é sobre a partição que o pedido faz
            // sentido: na abertura, como na autônoma.
            Casca::EmbutidoIframe => PoliticaArmazenamento::PedirNaAbertura,
            // In-page a origem é do anfitrião; quem pede é ele.
            Casca::EmbutidoInPage => PoliticaArmazenamento::NaoPedir,
        }
    }

    /// A promessa de device desta casca no contexto dado.
    pub fn promessa_device(&self, contexto: ContextoIframe) -> PromessaDevice {
        match self {
            // Origem própria, janela de topo: um device.
            Casca::Autonoma => PromessaDevice::UmDevice,
            // O armazenamento é o do anfitrião: um device por
            // site, em qualquer contexto.
            Casca::EmbutidoInPage => PromessaDevice::UmDevicePorAnfitriao,
            // O veredito do estudo: em contexto de terceiro, o
            // IndexedDB é particionado por site anfitrião — e a
            // concessão da Storage Access API não troca o balde
            // (ela concede cookies). Um device só em primeira
            // parte.
            Casca::EmbutidoIframe => match contexto {
                ContextoIframe::PrimeiraParte => PromessaDevice::UmDevice,
                ContextoIframe::TerceiroSemConcessao | ContextoIframe::TerceiroComConcessao => {
                    PromessaDevice::UmDevicePorAnfitriao
                }
            },
        }
    }
}

/// O texto do modelo de confiança que a superfície desta casca
/// exibe no modo dado (spec de desenho, §10): declarado, nunca
/// escondido.
pub fn texto_confianca(casca: Casca, modo: ModoBackend) -> &'static str {
    match (casca, modo) {
        (Casca::Autonoma, ModoBackend::Direto) => {
            "Modo direto: quem cifra é este navegador — o device OMEMO mora aqui e a chave não sai dele."
        }
        (Casca::Autonoma, ModoBackend::Sereno) => {
            "Modo Sereno: quem cifra é o Sereno — verificar um contato aqui é verificar a visão que o Sereno tem dele."
        }
        (Casca::EmbutidoInPage, ModoBackend::Direto) => {
            "Modo direto embutido in-page: quem cifra é este navegador, mas o anfitrião alcança o texto claro, o token e a chave — nesta página, confia-se também no anfitrião."
        }
        (Casca::EmbutidoInPage, ModoBackend::Sereno) => {
            "Modo Sereno embutido in-page: quem cifra é o Sereno, mas o texto claro e o token pousam na origem do anfitrião — o Sereno protege a chave, não o texto, nesta embalagem."
        }
        (Casca::EmbutidoIframe, ModoBackend::Direto) => {
            "Modo direto no iframe: quem cifra é este navegador, na origem do Cochicho — o anfitrião ganha a janela, não as chaves."
        }
        (Casca::EmbutidoIframe, ModoBackend::Sereno) => {
            "Modo Sereno no iframe: quem cifra é o Sereno, e o anfitrião ganha a janela — não o token, não o texto."
        }
    }
}

/// A declaração de armazenamento que a superfície desta casca
/// exibe no contexto dado: de onde o device vive, dito em voz
/// alta (spec de desenho, §9 com o veredito do estudo).
pub fn declaracao_armazenamento(casca: Casca, contexto: ContextoIframe) -> &'static str {
    match casca {
        Casca::Autonoma => "O device mora na origem do Cochicho: um device só, neste navegador.",
        Casca::EmbutidoInPage => {
            "O device mora na origem do anfitrião: um device separado em cada site onde o Cochicho está embutido."
        }
        Casca::EmbutidoIframe => match contexto {
            ContextoIframe::PrimeiraParte => {
                "O device mora na origem do Cochicho: um device só, o mesmo em qualquer site."
            }
            // Medido na bancada do #273: sem concessão e com
            // concessão, a declaração é a mesma — a concessão não
            // funde os devices.
            ContextoIframe::TerceiroSemConcessao | ContextoIframe::TerceiroComConcessao => {
                "Neste site, o Cochicho guarda um device separado por site anfitrião: o armazenamento é particionado por site, e os contatos veem um device para cada site onde o Cochicho está embutido."
            }
        },
    }
}
