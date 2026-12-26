// Carregador in-page do Cochicho (lauda#273, decisão 4).
//
// O anfitrião inclui este arquivo e chama
// `CochichoEmbutido.montar(elemento, config)`. A config é o
// contrato de injeção da spec de desenho (§11): sessão injetada
// (jid + segredo, ou jid + token_sessao), token_oidc, ou nada
// (a casca mostra o login próprio). A validação completa é a da
// crate (`injecao.rs`); este espelho fino recusa a ambiguidade
// óbvia antes de carregar o bundle.
//
// Aviso da §10, que é parte do contrato: in-page, o script do
// anfitrião alcança texto claro, token e, no modo direto, a
// chave. Pra terceiros, a embalagem indicada é o iframe.
window.CochichoEmbutido = {
  montar: function (elemento, config) {
    config = config || {};
    var formas = ["segredo", "token_sessao", "token_oidc"].filter(
      (campo) => typeof config[campo] === "string" && config[campo] !== ""
    );
    if (formas.length > 1) {
      throw new Error("injecao-ambigua");
    }
    if (formas.length === 1 && formas[0] !== "token_oidc" && !config.jid) {
      throw new Error("injecao-sem-jid");
    }
    if (!elemento.id) {
      elemento.id = "cochicho";
    }
    var script = document.createElement("script");
    script.src = (config.origem || "") + "/cochicho.js";
    script.onload = function () {
      Cochicho.montar(document.getElementById('cochicho'), config);
    };
    script.onerror = function () {
      elemento.textContent =
        "O bundle do Cochicho não carregou desta origem.";
    };
    document.head.appendChild(script);
  },
};
