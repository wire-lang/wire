`timescale 1ns / 1ns
module Count__D_Fast (
    input wire fclk,
    input wire frst,
    output wire [3:0] count,
    output wire async_reset
);
    /* verilator lint_off SYNCASYNCNET */
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t0 = c;
    wire _t1 = 1'd1;
    wire [3:0] _t4 = c + 4'd1;
    always @(posedge fclk or posedge frst) begin
        if (frst) begin
            c <= 4'd0;
        end else begin
            c <= _t4;
        end
    end
    assign count = _t0;
    assign async_reset = _t1;
    /* verilator lint_on SYNCASYNCNET */
endmodule
