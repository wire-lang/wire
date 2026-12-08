`timescale 1ns / 1ns
module Counter (
    /* verilator lint_off SYNCASYNCNET */
    input wire clk_n,
    input wire rst_n,
    input wire en,
    output wire [3:0] count,
    output wire wrap
);
    reg [3:0] c;
    initial c = 4'd0;
    always @(negedge clk_n or negedge rst_n) begin
        if (!rst_n) begin
            c <= 4'd0;
        end else begin
            c <= en ? c + 4'd1 : c;
        end
    end
    assign count = c;
    assign wrap = en ? (c == 4'hf ? 1'b1 : 1'b0) : 1'b0;
    /* verilator lint_on SYNCASYNCNET */
endmodule
