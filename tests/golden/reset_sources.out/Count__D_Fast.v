// Count::<Fast>  (reset_sources.wire)
`timescale 1ns / 1ns
module Count__D_Fast (
    /* verilator lint_off SYNCASYNCNET */
    input wire fclk,
    input wire frst,
    output wire [3:0] count,
    output wire async_reset
);
    reg [3:0] c;
    initial c = 4'd0;
    always @(posedge fclk or posedge frst) begin
        if (frst) begin
            c <= 4'd0;
        end else begin
            c <= c + 4'd1;
        end
    end
    assign count = c;
    assign async_reset = 1'b1;
    /* verilator lint_on SYNCASYNCNET */
endmodule
