// Step::<twice::<u<8>>, 100>  (comptime.wire)
`timescale 1ns / 1ns
module Step__F_5twice_u8__LIMIT_100 (
    input wire clk,
    input wire rst,
    input wire [7:0] x,
    output wire [7:0] y
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [7:0] r;
    initial r = 8'd1;
    always @(posedge clk) begin
        if (rst) begin
            r <= 8'd1;
        end else begin
            r <= 8'h64 <= r ? x : r + r;
        end
    end
    assign y = r;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
