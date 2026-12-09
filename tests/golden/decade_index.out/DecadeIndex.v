// DecadeIndex  (decade_index.wire)
`timescale 1ns / 1ns
module DecadeIndex (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] count,
    output wire done
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] c_t0 = 4'ha - 4'd1;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
        end else begin
            c <= en ? (c_t0 <= c ? c - c_t0 : c + 4'd1) : c;
        end
    end
    assign count = c;
    assign done = c == 4'd9;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
