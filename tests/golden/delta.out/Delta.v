// Delta  (delta.wire)
`timescale 1ns / 1ns
module Delta (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire signed [8:0] diff,
    output wire a_bigger,
    output wire signed [8:0] clamped
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    wire [8:0] diff_t0 = {1'b0, a} - {1'b0, b};
    assign diff = $signed(diff_t0);
    assign a_bigger = $signed(9'd0) < $signed(diff_t0);
    assign clamped = $signed($signed(diff_t0) < $signed(9'h19c) ? 9'h19c : diff_t0);
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
